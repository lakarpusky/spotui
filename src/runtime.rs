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

type Term = Terminal<CrosstermBackend<Stdout>>;

/// Serializes Web API calls: a minimum spacing between any two, plus a cooldown
/// pushed forward on 429 so every caller waits it out.
struct RateGate(tokio::sync::Mutex<Instant>);

impl RateGate {
    fn new() -> Self {
        Self(tokio::sync::Mutex::new(Instant::now()))
    }

    async fn wait(&self) {
        let dur = {
            let mut next = self.0.lock().await;
            let now = Instant::now();
            let at = (*next).max(now);
            *next = at + SPACING;
            at.saturating_duration_since(now)
        };
        if !dur.is_zero() {
            time::sleep(dur).await;
        }
    }

    async fn penalize(&self, secs: u64) {
        let mut next = self.0.lock().await;
        *next = (*next).max(Instant::now()) + Duration::from_secs(secs);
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

        tokio::spawn(async move {
            let mut backoff = 2u64;
            loop {
                if gated {
                    gate.wait().await;
                }
                let action = dispatch(&effect, &api, &player).await;
                if is_rate_limited(&action) && backoff <= 32 {
                    gate.penalize(backoff).await;
                    backoff *= 2;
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
        FetchArtistDiscography { uri } => {
            let counts = api.artist_discography(uri).await;
            if let Err(e) = &counts {
                tracing::warn!(%uri, %e, "artist discography failed");
            }
            Some(Action::LoadedArtistDiscography { uri: uri.clone(), counts: counts.ok() })
        }
        FetchPlaylistStats { uri } => {
            let stats = api.playlist_stats(uri).await;
            if let Err(e) = &stats {
                tracing::warn!(%uri, %e, "playlist stats failed");
            }
            Some(Action::LoadedPlaylistStats { uri: uri.clone(), stats: stats.ok() })
        }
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

fn fire<E: std::fmt::Display>(r: Result<(), E>) -> Option<Action> {
    match r {
        Ok(()) => None,
        Err(e) => Some(Action::PortFailed(e.to_string())),
    }
}
