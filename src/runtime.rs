//! The runtime: owns the single `AppState`, drains one action channel, calls
//! the pure reducer, and dispatches the returned effects onto adapter tasks.
//! Input, the render tick, and the playback poll all become Actions.
//!
//! State is loop-owned: spawned tasks never touch it, they only send Actions
//! back. All Web API traffic passes through one `RateGate` so calls are spaced,
//! bursts are avoided, and a 429 backs everything off instead of hammering.

use std::io::Stdout;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, EventStream};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::time;

use crate::app::ports::{Player, SpotifyApi};
use crate::app::{bootstrap_effects, reduce, Action, AppState, Effect};
use crate::ui::{keymap, render};

const PAGE: u32 = 50;
const TICK: Duration = Duration::from_millis(250);
const SPACING: Duration = Duration::from_millis(300);
/// Background calls wait until the user's own calls have been quiet this long.
const IDLE: Duration = Duration::from_secs(2);
/// After a 429, background calls stand down this long.
const BACKGROUND_PAUSE: Duration = Duration::from_secs(3 * 60);

type Term = Terminal<CrosstermBackend<Stdout>>;

/// Serializes Web API calls: a minimum spacing between any two, plus a cooldown
/// pushed forward on 429 so every caller waits it out. Two priorities: the
/// user's calls go first; background calls only go once those have been quiet
/// for `IDLE`, and stand down for `BACKGROUND_PAUSE` after any 429.
struct RateGate(tokio::sync::Mutex<GateState>);

struct GateState {
    /// Earliest time the next call may go.
    next: Instant,
    last_foreground: Instant,
    background_paused_until: Instant,
}

impl RateGate {
    fn new() -> Self {
        let now = Instant::now();
        Self(tokio::sync::Mutex::new(GateState { next: now, last_foreground: now, background_paused_until: now }))
    }

    async fn wait(&self, background: bool) {
        loop {
            let dur = {
                let mut g = self.0.lock().await;
                let now = Instant::now();
                if background {
                    let ready = g.next.max(g.last_foreground + IDLE).max(g.background_paused_until);
                    if ready <= now {
                        g.next = now + SPACING;
                        return;
                    }
                    ready - now
                } else {
                    let at = g.next.max(now);
                    g.next = at + SPACING;
                    g.last_foreground = at;
                    at - now
                }
            };
            if !dur.is_zero() {
                time::sleep(dur).await;
            }
            if !background {
                return;
            }
            // Background: re-check, a user call may have come in meanwhile.
        }
    }

    async fn penalize(&self, secs: u64) {
        let mut g = self.0.lock().await;
        let now = Instant::now();
        g.next = g.next.max(now) + Duration::from_secs(secs);
        g.background_paused_until = now + BACKGROUND_PAUSE;
    }
}

fn is_rate_limited(action: &Option<Action>) -> bool {
    matches!(action, Some(Action::PortFailed(m)) if m.contains("429"))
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
    ) -> Self {
        Self { state: AppState::new(), api, player, tx, gate: Arc::new(RateGate::new()), viewports: Default::default() }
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
                Some(action) = rx.recv() => self.apply(action),
                _ = tick.tick() => self.apply(Action::Tick),
            }

            if self.state.should_quit {
                break;
            }
            terminal.draw(|f| render::draw(f, &self.state, &mut self.viewports))?;
        }
        Ok(())
    }

    fn apply(&mut self, action: Action) {
        for effect in reduce(&mut self.state, action) {
            self.spawn(effect);
        }
    }

    /// Run one effect on a task; its result returns as an Action. Retries on a
    /// 429 with growing backoff, pacing through the shared gate.
    fn spawn(&self, effect: Effect) {
        let api = self.api.clone();
        let player = self.player.clone();
        let tx = self.tx.clone();
        let gate = self.gate.clone();

        // Only Web API calls share the rate gate; local player calls run at once.
        let gated = !matches!(
            effect,
            Effect::Play { .. } | Effect::Pause | Effect::Resume | Effect::Seek { .. } | Effect::SetVolume(_)
        );
        let background = effect.is_background();

        tokio::spawn(async move {
            let mut backoff = 2u64;
            loop {
                if gated {
                    gate.wait(background).await;
                }
                let action = dispatch(&effect, &api, &player).await;
                // Background calls never give up on a 429: they just wait out the pause.
                if is_rate_limited(&action) && (background || backoff <= 32) {
                    gate.penalize(backoff.min(32)).await;
                    backoff = (backoff * 2).min(64);
                    continue;
                }
                if let Some(Action::PortFailed(msg)) = &action {
                    tracing::warn!(?effect, %msg, "port call failed");
                }
                if let Some(action) = action {
                    let _ = tx.send(action);
                }
                return;
            }
        });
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
        FetchReleaseCount { uri, group } => background(api.release_count(uri, *group).await, effect, |count| {
            Action::LoadedReleaseCount { uri: uri.clone(), group: *group, count }
        }),
        FetchCover { url } => Some(match api.cover(url).await {
            Ok(cover) => Action::LoadedCover(url.clone(), cover),
            Err(e) => Action::PortFailed(e.to_string()),
        }),
        Search { query, cat, offset } => {
            // Debounce typing; paging in more results needn't wait.
            if *offset == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            match api.search(query, *cat, *offset).await {
                Ok(page) => Some(Action::LoadedSearch { query: query.clone(), cat: *cat, offset: *offset, page }),
                Err(e) => Some(Action::PortFailed(e.to_string())),
            }
        }
        CreatePlaylist { name } => fire(api.create_playlist(name).await.map(|_| ())),
        AddToPlaylist { playlist, track } => fire(api.add_to_playlist(playlist, track).await),

        Play { context, track } => fire(player.play(context, track).await),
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
