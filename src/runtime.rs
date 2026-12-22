//! The runtime: owns the single `AppState`, drains one action channel, calls
//! the pure reducer, and dispatches the returned effects onto adapter tasks.
//! Input, the render tick, and the playback poll all become Actions.
//!
//! State is loop-owned: spawned tasks never touch it, they only send Actions
//! back. Web API calls are paced by `gate::RateGate` at the HTTP layer; this
//! file marks background effects for it and retries short rate limits.

use std::io::Stdout;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{Event, EventStream};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::time;

use crate::app::ports::{Player, SpotifyApi, PAGE};
use crate::app::{bootstrap_effects, reduce, Action, AppState, Effect};
use crate::gate::{RateGate, BACKGROUND, MAX_RETRY_WAIT};
use crate::ui::{keymap, render};

const TICK: Duration = Duration::from_millis(250);

type Term = Terminal<CrosstermBackend<Stdout>>;

/// Retries of a rate-limited call before it counts as failed (Spotify
/// recommends three to five).
const MAX_RETRIES: u32 = 3;

/// Up to a second of spread, so retries don't land in lockstep.
fn jitter() -> Duration {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos());
    Duration::from_millis(u64::from(nanos.unwrap_or(0) % 1000))
}

fn is_rate_limited(action: &Option<Action>) -> bool {
    matches!(action, Some(Action::PortFailed(m)) if m.contains("429"))
}

/// The seconds in a 429 message's "retry after Ns".
fn retry_after(action: &Option<Action>) -> Option<u64> {
    let Some(Action::PortFailed(m)) = action else { return None };
    m.split("retry after ").nth(1)?.trim_end_matches('s').parse().ok()
}

fn wait_label(secs: u64) -> String {
    match secs {
        0..=90 => "a minute".into(),
        91..=5399 => format!("{} minutes", secs.div_ceil(60)),
        _ => format!("{} hours", secs.div_ceil(3600)),
    }
}

pub struct Runtime {
    state: AppState,
    api: Arc<dyn SpotifyApi>,
    player: Arc<dyn Player>,
    tx: UnboundedSender<Action>,
    gate: Arc<RateGate>,
    viewports: render::Viewports,
}

impl Runtime {
    pub fn new(
        api: Arc<dyn SpotifyApi>,
        player: Arc<dyn Player>,
        tx: UnboundedSender<Action>,
        gate: Arc<RateGate>,
    ) -> Self {
        Self { state: AppState::new(), api, player, tx, gate, viewports: Default::default() }
    }

    pub async fn run(
        mut self,
        terminal: &mut Term,
        mut rx: mpsc::UnboundedReceiver<Action>,
        initial_context: Option<String>,
    ) -> anyhow::Result<()> {
        self.state.active_context = initial_context.clone();
        for effect in bootstrap_effects(initial_context) {
            self.spawn(effect);
        }

        let mut events = EventStream::new();
        let mut tick = time::interval(TICK);

        terminal.draw(|f| render::draw(f, &self.state, &mut self.viewports))?;
            self.sync_columns();

        loop {
            tokio::select! {
                maybe_event = events.next() => {
                    match maybe_event {
                        Some(Ok(Event::Key(key))) => {
                            if let Some(action) = keymap::resolve(&self.state, key) {
                                self.apply(action);
                            }
                        }
                        Some(Ok(Event::Resize(_, _))) => {}
                        Some(Err(_)) | None => break,
                        _ => {}
                    }
                }
                Some(action) = rx.recv() => {
                    // A browser login prints its URL over the screen; repaint it all.
                    if matches!(action, Action::Connection(_)) {
                        terminal.clear()?;
                    }
                    self.apply(action)
                }
                _ = tick.tick() => self.apply(Action::Tick),
            }

            if self.state.should_quit {
                break;
            }
            terminal.draw(|f| render::draw(f, &self.state, &mut self.viewports))?;
            self.sync_columns();
        }
        Ok(())
    }

    /// Up/down on the artist grid need its width, known only from the last draw.
    fn sync_columns(&mut self) {
        let cols = self.viewports.artist_cols();
        if cols != self.state.artist_cols {
            self.apply(Action::ArtistColumns(cols));
        }
    }

    fn apply(&mut self, action: Action) {
        for effect in reduce(&mut self.state, action) {
            self.spawn(effect);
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
        let background = effect.is_background();

        tokio::spawn(BACKGROUND.scope(background, async move {
            let mut backoff = 2u64;
            let mut retries = 0;
            loop {
                let mut action = dispatch(&effect, &api, &player).await;
                if is_rate_limited(&action) {
                    // Spotify's Retry-After when it sends one, else our backoff.
                    let wait = retry_after(&action).unwrap_or(backoff);
                    gate.penalize(wait).await;
                    // Spotify's guidance: a few retries, then treat it as failed.
                    if retries < MAX_RETRIES && wait <= MAX_RETRY_WAIT {
                        retries += 1;
                        backoff *= 2;
                        time::sleep(jitter()).await;
                        continue;
                    }
                    if background {
                        // The lane stays parked on this job: nothing more is
                        // fetched in the background this session.
                        tracing::warn!(?effect, "background call dropped after rate limits");
                        return;
                    }
                    action = Some(Action::PortFailed(format!(
                        "Spotify is limiting how often spotui can call it. Try again in {}.",
                        wait_label(wait)
                    )));
                }
                if let Some(Action::PortFailed(msg)) = &action {
                    tracing::warn!(?effect, %msg, "port call failed");
                }
                if let Some(action) = action {
                    let _ = tx.send(action);
                }
                return;
            }
        }));
    }

}

/// Execute one effect against the adapters, mapping the outcome to an Action.
async fn dispatch(
    effect: &Effect,
    api: &Arc<dyn SpotifyApi>,
    player: &Arc<dyn Player>,
) -> Option<Action> {
    use Effect::*;
    match effect {
        FetchPlaylists { offset } => Some(result(api.playlists(*offset, PAGE).await, Action::LoadedPlaylists)),
        FetchArtists { after } => Some(result(api.artists(after.as_ref(), PAGE).await, Action::LoadedArtists)),
        FetchAlbums { offset } => Some(result(api.albums(*offset, PAGE).await, Action::LoadedAlbums)),
        FetchTracks { context, offset } => {
            match api.tracks(context, *offset, PAGE).await {
                Ok(page) => Some(Action::LoadedTracks(context.clone(), page)),
                Err(e) => Some(Action::PortFailed(e.to_string())),
            }
        }
        FetchPlaylistLengths { uri, offset } => background(api.playlist_lengths(uri, *offset).await, effect, |page| {
            Action::LoadedPlaylistLengths { uri: uri.clone(), offset: *offset, page }
        }),
        FetchReleases { uri, group, offset } => Some(match api.artist_releases(uri, *group, *offset).await {
            Ok(page) => Action::LoadedReleases(uri.clone(), *group, page),
            Err(e) => Action::PortFailed(e.to_string()),
        }),
        PeekReleases { uris } => {
            let mut found = Vec::new();
            for uri in uris {
                if let Some(total) = api.cached_release_total(uri).await {
                    found.push((uri.clone(), total));
                }
            }
            Some(Action::PeekedReleases(found))
        }
        FetchCover { url } => Some(match api.cover(url).await {
            Ok(cover) => Action::LoadedCover(url.clone(), cover),
            Err(e) => Action::PortFailed(e.to_string()),
        }),
        Search { query, cat, offset } => {
            // Typing is debounced by the reducer (`search_due`), so this is one query.
            match api.search(query, *cat, *offset).await {
                Ok(page) => Some(Action::LoadedSearch { query: query.clone(), cat: *cat, offset: *offset, page }),
                Err(e) => Some(Action::PortFailed(e.to_string())),
            }
        }
        CreatePlaylist { name } => fire(api.create_playlist(name).await.map(|_| ())),
        AddToPlaylist { playlist, track } => fire(api.add_to_playlist(playlist, track).await),
        Edit(edit) => {
            use crate::app::action::Edit::*;
            let uri = edit.uri().to_string();
            let done = match edit {
                Like(_) | Save(_) | Follow(_) => api.save_to_library(&uri).await,
                Unlike(_) | Unsave(_) | Unfollow(_) => api.remove_from_library(&uri).await,
                Remove { playlist, .. } => api.remove_from_playlist(playlist, &uri).await,
            };
            Some(result(done, |()| Action::Edited(edit.clone())))
        }
        // Only for a ✓: a failure is logged, not shown.
        CheckSaved { uri } => background(api.in_library(uri).await, effect, |saved| Action::CheckedSaved(uri.clone(), saved)),

        Play { context, track, position_ms, paused } => fire(player.play(context, track, *position_ms, *paused).await),
        Reconnect => fire(player.reconnect().await),
        Pause => fire(player.pause().await),
        Resume => fire(player.resume().await),
        Seek { position_ms } => fire(player.seek(*position_ms).await),
        SetVolume(v) => fire(player.set_volume(*v).await),
    }
}

fn result<T, E: std::fmt::Display>(r: Result<T, E>, ok: impl FnOnce(T) -> Action) -> Action {
    match r {
        Ok(v) => ok(v),
        Err(e) => Action::PortFailed(e.to_string()),
    }
}

/// Background failures are logged, never shown: they come back as `None`.
/// A 429 still returns as `PortFailed`, so `spawn` retries it.
fn background<T, E: std::fmt::Display>(
    r: Result<T, E>,
    effect: &Effect,
    done: impl FnOnce(Option<T>) -> Action,
) -> Option<Action> {
    match r {
        Ok(v) => Some(done(Some(v))),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("429") {
                return Some(Action::PortFailed(msg));
            }
            tracing::warn!(?effect, %msg, "background call failed");
            Some(done(None))
        }
    }
}

fn fire<E: std::fmt::Display>(r: Result<(), E>) -> Option<Action> {
    match r {
        Ok(()) => None,
        Err(e) => Some(Action::PortFailed(e.to_string())),
    }
}
