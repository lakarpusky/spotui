//! Owns the single `App`: input, the tick and effect results become Actions for
//! the reducer. Spawned tasks never touch state, they only send Actions back.

use std::future::Future;
use std::io::Stdout;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{Event, EventStream};
use futures_util::{FutureExt, StreamExt};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::time;

use crate::adapters::storage::{save_session, save_settings, session_path, settings_path};
use crate::adapters::web::endpoints::read_added;
use crate::adapters::web::gate::{retrying, OnRetry, RateGate, BACKGROUND, LENGTHS, MAX_RETRY_WAIT, ON_RETRY, UPDATE};
use crate::app::model::{Connection, Uri};
use crate::app::nav::Overlay;
use crate::app::ports::{Player, PortError, PortResult, SpotifyApi, PAGE};
use crate::app::session::Session;
use crate::app::settings::Settings;
use crate::app::{bootstrap_effects, snapshot, update, Action, App, Effect, Intent};
use crate::timing::{self, Tally, Timer};
use crate::ui::covers::Covers;
use crate::ui::{keymap, theme, view};

#[cfg(test)]
mod tests;

const TICK: Duration = Duration::from_millis(250);

type Term = Terminal<CrosstermBackend<Stdout>>;

/// Retries of a rate-limited call before it counts as failed (Spotify
/// recommends three to five).
const MAX_RETRIES: u32 = 3;

/// Up to a second of spread, so retries don't land in lockstep.
fn jitter() -> Duration {
    Duration::from_millis(fastrand::u64(0..1000))
}

/// What an effect came to: the Action to send, if any, or why it failed.
type Outcome = PortResult<Option<Action>>;

fn wait_label(secs: u64) -> String {
    match secs {
        0..=90 => "a minute".into(),
        91..=5399 => format!("{} minutes", secs.div_ceil(60)),
        _ => format!("{} hours", secs.div_ceil(3600)),
    }
}

/// A `kill` or a closed window quits as Ctrl+C does, so the terminal is given
/// back and a library change on its way still finishes.
fn quit_on_signals(tx: &UnboundedSender<Action>) -> std::io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    for kind in [SignalKind::terminate(), SignalKind::hangup()] {
        let (mut signals, tx) = (signal(kind)?, tx.clone());
        tokio::spawn(async move {
            while signals.recv().await.is_some() {
                let _ = tx.send(Action::Terminate);
            }
        });
    }
    Ok(())
}

pub struct Runtime {
    state: App,
    api: Arc<dyn SpotifyApi>,
    player: Arc<dyn Player>,
    tx: UnboundedSender<Action>,
    gate: Arc<RateGate>,
    viewports: view::Viewports,
    /// As last written to disk.
    saved: Settings,
    reduces: Tally,
    draws: Tally,
}

impl Runtime {
    pub fn new(
        api: Arc<dyn SpotifyApi>,
        player: Arc<dyn Player>,
        tx: UnboundedSender<Action>,
        gate: Arc<RateGate>,
        settings: Settings,
        connection: Connection,
    ) -> Self {
        let mut state = App::with_settings(settings.clone());
        let (viewports, reduces, draws) = Default::default();
        state.connection = connection;
        Self { state, api, player, tx, gate, viewports, saved: settings, reduces, draws }
    }

    pub async fn run(
        mut self,
        terminal: &mut Term,
        mut rx: mpsc::UnboundedReceiver<Action>,
        last: Session,
        logout: &mut bool,
        again: &mut bool,
        startup: Timer,
    ) -> anyhow::Result<()> {
        for effect in bootstrap_effects(&mut self.state, last) {
            self.spawn(effect);
        }

        quit_on_signals(&self.tx)?;
        // Before the events: both read the terminal's answers themselves.
        {
            let _t = timing::start("terminal background query");
            theme::use_light(theme::terminal_is_light());
        }
        {
            let _t = timing::start("terminal image support query");
            self.viewports.covers = Covers::query();
        }
        let mut events = EventStream::new();
        let mut tick = time::interval(TICK);

        let mut shown = self.state.clock();

        {
            let _t = timing::start("first draw");
            terminal.draw(|f| view::draw(f, &self.state, &mut self.viewports))?;
        }
        drop(startup);
        // The last draw's sizes changed the state, which isn't on screen yet.
        let mut stale = self.sync_columns().await;

        // Time spent waiting since the last key. Drawing doesn't count, so a
        // paste reads as one even when the screen is slow.
        let mut waited = Duration::ZERO;
        // Why the screen or the keys stopped working (a closed window). Nothing
        // more is read or drawn, but a library change on its way still finishes.
        let mut lost: Option<std::io::Error> = None;
        loop {
            let idle = time::Instant::now();
            let mut changed = true;
            tokio::select! {
                maybe_event = events.next(), if lost.is_none() => {
                    waited += idle.elapsed();
                    match maybe_event {
                        Some(Ok(Event::Key(key))) => {
                            if let Some(intent) = keymap::resolve(&self.state, key) {
                                let gap = std::mem::take(&mut waited);
                                // A held Backspace repeats faster than a hand types.
                                let counts = !matches!(intent, Intent::CommandBackspace);
                                if counts && matches!(self.state.nav.overlay, Overlay::Command { .. }) {
                                    self.apply(Action::KeyAfter(gap)).await;
                                }
                                self.apply(Action::Do(intent)).await;
                            }
                        }
                        Some(Ok(Event::Resize(_, _))) => {}
                        Some(Err(e)) => lost = Some(e),
                        None => lost = Some(std::io::ErrorKind::UnexpectedEof.into()),
                        _ => {}
                    }
                }
                Some(action) = rx.recv() => {
                    waited += idle.elapsed();
                    // A browser login prints its URL over the screen; repaint it all.
                    if matches!(action, Action::Connection(_) | Action::LoggedIn | Action::PortFailed(Effect::Login, _)) {
                        // A screen that can't be cleared can't be drawn: seen below.
                        let _ = terminal.clear();
                        self.viewports.covers.resend();
                    }
                    self.apply(action).await;
                }
                _ = tick.tick() => {
                    waited += idle.elapsed();
                    if lost.is_some() {
                        self.apply(Action::Terminate).await;
                    }
                    let asked = self.apply(Action::Tick).await;
                    self.save_settings();
                    changed = asked || stale || self.state.clock() != shown;
                }
            }

            if self.state.should_quit {
                break;
            }
            if lost.is_none() && changed {
                shown = self.state.clock();
                let since = std::time::Instant::now();
                let mut built = Duration::ZERO;
                let drawn = terminal
                    .draw(|f| {
                        let since = std::time::Instant::now();
                        view::draw(f, &self.state, &mut self.viewports);
                        built = since.elapsed();
                    })
                    .map(drop);
                let took = since.elapsed();
                self.draws.add("draw", took);
                // The rest of it is comparing with the last frame and writing it out.
                if took >= timing::SLOW {
                    timing::took("draw, of it building the frame", built);
                }
                match drawn {
                    Ok(()) => stale = self.sync_columns().await,
                    Err(e) => lost = Some(e),
                }
            }
        }
        self.save_settings();
        self.reduces.report("reduce");
        self.draws.report("draw");
        if let Some(why) = self.state.start_failed.take() {
            return Err(anyhow::anyhow!(why));
        }
        if self.state.start_over {
            *again = true;
            return Ok(());
        }
        // Only on leaving: the position changes all the time while playing.
        if let Err(e) = session_path().and_then(|path| save_session(&path, &snapshot(&self.state))) {
            tracing::warn!(%e, "couldn't save where you were");
        }
        *logout = self.state.logout;
        lost.map_or(Ok(()), |e| {
            tracing::warn!(%e, "lost the terminal");
            Err(e.into())
        })
    }

    /// On each tick rather than each change, so a held volume key writes a few
    /// times a second at most.
    fn save_settings(&mut self) {
        let now = self.state.settings();
        if now == self.saved {
            return;
        }
        if let Err(e) = settings_path().and_then(|path| save_settings(&path, &now)) {
            tracing::warn!(%e, "couldn't save the settings");
        }
        self.saved = now;
    }

    /// Up/down on the artist grid need its width, known only from the last draw.
    async fn sync_columns(&mut self) -> bool {
        let mut changed = false;
        let cols = self.viewports.artist_cols();
        if cols != self.state.nav.artist_cols {
            self.apply(Action::ArtistColumns(cols)).await;
            changed = true;
        }
        let (library_max, one_pane) = self.viewports.layout();
        if (library_max, one_pane) != (self.state.nav.lib_max, self.state.nav.one_pane) {
            self.apply(Action::Layout { library_max, one_pane }).await;
            changed = true;
        }
        changed
    }

    /// Whether it asked for any work.
    async fn apply(&mut self, action: Action) -> bool {
        let tick = matches!(action, Action::Tick);
        let logged = tracing::enabled!(tracing::Level::DEBUG).then(|| name(&action));
        let since = std::time::Instant::now();
        let effects = update(&mut self.state, action);
        self.reduces.add("reduce", since.elapsed());
        let asked = !effects.is_empty();
        if let Some(action) = logged.filter(|_| !tick || asked) {
            let songs = self.state.songs();
            tracing::debug!(
                action,
                effects = ?effects.iter().map(name).collect::<Vec<_>>(),
                list = self.state.nav.list().unwrap_or("-"),
                loaded = songs.items.len(),
                total = songs.total,
                loading = songs.loading,
                cursor = self.state.track_cursor().selected,
                "state"
            );
        }
        // Only an idle tick is known to leave the lists as they were.
        if !tick || asked {
            self.viewports.forget_lists();
        }
        for effect in effects {
            if effect.is_control() {
                self.control(effect).await;
            } else {
                self.spawn(effect);
            }
        }
        asked
    }

    /// In place, one after the other: as tasks, two quick presses could reach
    /// the player in the wrong order. They only hand it a command, so they
    /// never hold the screen up.
    async fn control(&self, effect: Effect) {
        let _t = timing::start(format!("player {}", name(&effect)));
        if let Err(e) = dispatch(&effect, &self.api, &self.player).await {
            tracing::warn!(?effect, %e, "player command failed");
            let said = e.explain(effect.doing());
            let _ = self.tx.send(Action::PortFailed(effect, said));
        }
    }

    /// Run one effect on a task; its result returns as an Action. Retries a
    /// short rate limit a few times. Each HTTP call waits its turn in the gate
    /// inside the adapter, so cache hits and player calls never wait.
    fn spawn(&self, effect: Effect) {
        let api = self.api.clone();
        let player = self.player.clone();
        let tx = self.tx.clone();
        let gate = self.gate.clone();
        let background = match &effect {
            Effect::UpdateTracks { .. } | Effect::ReadLiked { .. } => Some(UPDATE),
            other => other.is_background().then_some(LENGTHS),
        };

        static TASKS: AtomicU64 = AtomicU64::new(0);
        let id = TASKS.fetch_add(1, Ordering::Relaxed);
        // Whether the user was told of a new try, so it's taken down after.
        let told = Arc::new(AtomicBool::new(false));
        let tell: OnRetry = {
            let (tx, told, doing) = (tx.clone(), told.clone(), effect.doing());
            Box::new(move |failed, attempt, of| {
                if background.is_none() {
                    told.store(true, Ordering::Relaxed);
                    let _ = tx.send(Action::Retrying(id, Some(failed.retrying(doing, attempt, of))));
                }
            })
        };

        let task = BACKGROUND.scope(background, async move {
            let _t = timing::start(format!("effect {}", name(&effect)));
            // A crash in there counts as a failure, or what waits for the
            // answer would wait for good.
            let call = || async {
                let run = AssertUnwindSafe(dispatch(&effect, &api, &player)).catch_unwind().await;
                run.unwrap_or_else(|_| {
                    Err(PortError::Other("Something went wrong inside spotui. The details are in its log.".into()))
                })
            };
            let Some(outcome) = wait_out_limits(&effect, &gate, call).await else { return };
            let action = match outcome {
                Ok(action) => action,
                Err(e) => {
                    tracing::warn!(?effect, %e, "port call failed");
                    let said = e.explain(effect.doing());
                    Some(Action::PortFailed(effect, said))
                }
            };
            if told.load(Ordering::Relaxed) {
                let _ = tx.send(Action::Retrying(id, None));
            }
            if let Some(action) = action {
                let _ = tx.send(action);
            }
        });
        tokio::spawn(ON_RETRY.scope(tell, task));
    }
}

/// Head start for what a page shows over its ✓.
const AFTER_THE_PAGE: Duration = Duration::from_millis(50);

/// An action's or effect's variant, without its data.
fn name(of: &impl std::fmt::Debug) -> String {
    format!("{of:?}").split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default().to_string()
}

/// Run `call` for `effect`, trying again after a short rate limit. `None` when
/// a background job gives up without a word.
async fn wait_out_limits<F, Fut>(effect: &Effect, gate: &RateGate, mut call: F) -> Option<Outcome>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Outcome>,
{
    let mut backoff = 2u64;
    let mut retries = 0;
    loop {
        let outcome = call().await;
        let Err(PortError::RateLimited { retry_after }) = outcome else { return Some(outcome) };
        // Spotify's Retry-After when it sends one, else our backoff.
        let wait = retry_after.unwrap_or(backoff);
        gate.penalize(wait).await;
        // Spotify's guidance: a few retries, then treat it as failed.
        if retries < MAX_RETRIES && wait <= MAX_RETRY_WAIT {
            retries += 1;
            backoff *= 2;
            retrying(&PortError::RateLimited { retry_after }, retries as usize, MAX_RETRIES as usize);
            time::sleep(jitter()).await;
            continue;
        }
        // One the user asked for says so instead (`UpdateTracks`).
        if matches!(effect, Effect::FetchPlaylistLengths { .. }) {
            // The lane stays parked on this job: nothing more is fetched in the
            // background this session.
            tracing::warn!(?effect, "background call dropped after rate limits");
            return None;
        }
        return Some(Err(PortError::Other(format!(
            "Spotify is limiting how often spotui can call it. Try again in {}.",
            wait_label(wait)
        ))));
    }
}

async fn dispatch(effect: &Effect, api: &Arc<dyn SpotifyApi>, player: &Arc<dyn Player>) -> Outcome {
    use Effect::*;
    match effect {
        FetchPlaylists { offset } => result(api.playlists(*offset, PAGE, false).await, Action::LoadedPlaylists),
        RecheckList { uri } => result(api.playlist_now(uri).await, |now| Action::RecheckedList(uri.clone(), now)),
        RecheckPlaylists => result(api.playlists(0, PAGE, true).await, Action::Rechecked),
        ReadLiked { songs } => result(api.liked_now(songs).await, |now| Action::LikedNow(Box::new(now))),
        FetchArtists { after } => result(api.artists(after.as_ref(), PAGE).await, Action::LoadedArtists),
        FetchAlbums { offset } => result(api.albums(*offset, PAGE).await, Action::LoadedAlbums),
        FetchTracks { context, offset } => {
            result(api.tracks(context, *offset, PAGE).await, |page| Action::LoadedTracks(context.clone(), page))
        }
        UpdateTracks { context, offset } => {
            result(api.tracks_again(context, *offset).await, |page| Action::UpdatedTracks(context.clone(), page))
        }
        FetchPlaylistLengths { uri, offset } => background(api.playlist_lengths(uri, *offset).await, effect, |page| {
            Action::LoadedPlaylistLengths { uri: uri.clone(), offset: *offset, page }
        }),
        FetchReleases { uri, group, offset } => result(api.artist_releases(uri, *group, *offset).await, |page| {
            Action::LoadedReleases(uri.clone(), *group, page)
        }),
        PeekReleases { uris } => {
            let mut found = Vec::new();
            for uri in uris {
                if let Some(total) = api.cached_release_total(uri).await {
                    found.push((uri.clone(), total));
                }
            }
            Ok(Some(Action::PeekedReleases(found)))
        }
        // Only decoration: a failure is logged, not shown.
        FetchCover { url } => {
            let cover = api.cover(url).await.inspect_err(|e| tracing::warn!(%url, %e, "cover failed")).ok();
            Ok(Some(Action::LoadedCover(url.clone(), cover)))
        }
        // Typing is debounced by the reducer (`search_due`), so this is one query.
        Search { query, cat, offset } => result(api.search(query, *cat, *offset).await, |page| Action::LoadedSearch {
            query: query.clone(),
            cat: *cat,
            offset: *offset,
            page,
        }),
        CreatePlaylist { name } => result(api.create_playlist(name).await, Action::CreatedPlaylist),
        Edit(edit) => {
            use crate::app::action::Edit::*;
            let uri = Uri::from(edit.uri());
            let done = match edit {
                Like(track) => api.like(track).await,
                Save(_) | Follow(_) => api.save_to_library(&uri).await,
                Unlike(_) | Unsave(_) | Unfollow(_) | Remove(_) => api.remove_from_library(&uri).await,
                TakeOut { playlist, .. } => api.remove_from_playlist(&playlist.uri, &uri).await,
                Add { playlist, .. } => match api.playlist_has(&playlist.uri, &uri).await {
                    Ok(true) => return Ok(Some(Action::AlreadyAdded(edit.clone()))),
                    Ok(false) => api.add_to_playlist(&playlist.uri, &uri).await,
                    Err(e) => Err(e),
                },
            };
            result(done, |()| Action::Edited(edit.clone()))
        }
        ReadAdded(lookup) => {
            result(read_added(api.as_ref(), &lookup.among).await, |all| Action::ReadAdded(lookup.clone(), all))
        }
        // Only for a ✓: a failure is logged, not shown.
        CheckSaved { uri } => {
            // The page's own request takes its turn in the gate first.
            time::sleep(AFTER_THE_PAGE).await;
            background(api.in_library(uri).await, effect, |saved| Action::CheckedSaved(uri.clone(), saved))
        }

        Play { context, track, position_ms, paused } => fire(player.play(context, track, *position_ms, *paused).await),
        Preload { track } => fire(player.preload(track).await),
        Reconnect => fire(player.reconnect().await),
        Login => api.log_in().await.map(|done| done.then_some(Action::LoggedIn)),
        Pause => fire(player.pause().await),
        Resume => fire(player.resume().await),
        Seek { position_ms } => fire(player.seek(*position_ms).await),
        SetVolume(v) => fire(player.set_volume(*v).await),
    }
}

fn result<T>(r: PortResult<T>, ok: impl FnOnce(T) -> Action) -> Outcome {
    r.map(|v| Some(ok(v)))
}

/// Background failures are logged, never shown: they come back as `None`.
/// A rate limit still returns as an error, so `spawn` retries it.
fn background<T>(r: PortResult<T>, effect: &Effect, done: impl FnOnce(Option<T>) -> Action) -> Outcome {
    match r {
        Ok(v) => Ok(Some(done(Some(v)))),
        Err(e @ PortError::RateLimited { .. }) => Err(e),
        Err(e) => {
            tracing::warn!(?effect, %e, "background call failed");
            Ok(Some(done(None)))
        }
    }
}

fn fire(r: PortResult<()>) -> Outcome {
    r.map(|()| None)
}
