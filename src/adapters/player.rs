//! In-process librespot player, driven *directly* — not through the Web API.
//!
//! We used to register as a Spotify Connect device and control it with
//! `PUT /me/player/play?device_id=…`. But Spotify drops that device from its
//! available list whenever the official app is around (a known, account-specific
//! Connect quirk), and every control call then 404s "Device not found". So
//! instead we own playback: load tracks straight into librespot's `Player`,
//! control it locally, and advance on its own end-of-track event. This is
//! independent of the Connect device list — the desktop app can't evict us.

use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use librespot::core::authentication::Credentials;
use librespot::core::cache::Cache;
use librespot::core::config::SessionConfig;
use librespot::core::session::Session;
use librespot::core::spotify_id::SpotifyId;
use librespot::core::SpotifyUri;
use librespot::oauth::OAuthClientBuilder;
use librespot::playback::audio_backend;
use librespot::playback::config::{AudioFormat, PlayerConfig};
use librespot::playback::mixer::{self, Mixer, MixerConfig};
use librespot::playback::player::{Player as LibrespotPlayer, PlayerEvent, PlayerEventChannel};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::model::{RepeatMode, Uri};
use crate::app::ports::{Player, PortError, PortResult};
use crate::app::Action;

use super::paths::config_dir;

/// librespot's keymaster id — the only client Spotify's access point accepts for
/// streaming. Accepts any 127.0.0.1 loopback redirect, so no app registration.
const KEYMASTER_ID: &str = "65b708073fc0480ea92a077233ca87bd";
const SESSION_REDIRECT: &str = "http://127.0.0.1:8888/login";
const SESSION_SCOPES: &[&str] = &["streaming", "user-read-email", "user-read-private"];

/// Owns the librespot player and mixer. Implements the `Player` port by driving
/// them directly — no network control plane, so nothing to go "not found".
pub struct Controller {
    player: Arc<LibrespotPlayer>,
    mixer: Arc<dyn Mixer>,
    // Kept alive so the session's background tasks keep running.
    _session: Session,
}

/// Start playback: connect the session (first run logs in via the browser;
/// later runs reuse cached credentials), build the player, and hand back a
/// controller plus the player's event stream.
pub async fn start() -> Result<(Arc<Controller>, PlayerEventChannel)> {
    let cache_dir = config_dir()?.join("librespot");
    let cache = Cache::new(Some(cache_dir), None, None, None).context("init librespot cache")?;

    let cached = cache.credentials();
    let session = Session::new(SessionConfig::default(), Some(cache));

    let credentials = match cached {
        Some(c) => c,
        None => Credentials::with_access_token(keymaster_login().await?),
    };
    // store=true caches reusable credentials for silent re-login next run.
    session
        .connect(credentials, true)
        .await
        .map_err(|e| anyhow!("session connect failed: {e}"))?;

    let backend = audio_backend::find(None).ok_or_else(|| anyhow!("no audio backend"))?;
    let mixer_fn = mixer::find(None).ok_or_else(|| anyhow!("no mixer"))?;
    let mixer = mixer_fn(MixerConfig::default()).map_err(|e| anyhow!("mixer init failed: {e}"))?;

    let player = LibrespotPlayer::new(
        PlayerConfig::default(),
        session.clone(),
        mixer.get_soft_volume(),
        move || backend(None, AudioFormat::default()),
    );

    let events = player.get_player_event_channel();
    let controller = Arc::new(Controller { player, mixer, _session: session });
    Ok((controller, events))
}

/// Forward the player's own events into the app as Actions. The one that
/// matters is `EndOfTrack` — that's how a track finishing drives the advance to
/// the next one, with no Web API and no device to lose.
pub fn forward_player_events(mut events: PlayerEventChannel, tx: UnboundedSender<Action>) {
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            let action = match event {
                PlayerEvent::EndOfTrack { .. } => Some(Action::TrackEnded),
                PlayerEvent::Unavailable { .. } => Some(Action::PlaybackFailed("track unavailable".into())),
                PlayerEvent::Stopped { .. } => Some(Action::PlaybackFailed("playback stopped".into())),
                _ => None,
            };
            if let Some(action) = action {
                if tx.send(action).is_err() {
                    break;
                }
            }
        }
    });
}

fn track_id(uri: &str) -> Option<SpotifyId> {
    let id = uri.rsplit(':').next().unwrap_or(uri);
    SpotifyId::from_base62(id).ok()
}

#[async_trait]
impl Player for Controller {
    async fn play(&self, _context: &Uri, track: &Uri) -> PortResult<()> {
        let id = track_id(track).ok_or_else(|| PortError::Other("invalid track id".into()))?;
        self.player.load(SpotifyUri::Track { id }, true, 0);
        Ok(())
    }
    async fn pause(&self) -> PortResult<()> {
        self.player.pause();
        Ok(())
    }
    async fn resume(&self) -> PortResult<()> {
        self.player.play();
        Ok(())
    }
    async fn next(&self) -> PortResult<()> {
        Ok(()) // advancement is driven by the reducer loading the next track
    }
    async fn previous(&self) -> PortResult<()> {
        Ok(())
    }
    async fn seek(&self, position_ms: u32) -> PortResult<()> {
        self.player.seek(position_ms);
        Ok(())
    }
    async fn set_volume(&self, volume: u8) -> PortResult<()> {
        let scaled = (volume as u32 * u16::MAX as u32 / 100) as u16;
        self.mixer.set_volume(scaled);
        Ok(())
    }
    async fn set_shuffle(&self, _on: bool) -> PortResult<()> {
        Ok(()) // playback order is chosen by the reducer, not the device
    }
    async fn set_repeat(&self, _repeat: RepeatMode) -> PortResult<()> {
        Ok(())
    }
    async fn enqueue(&self, _track: &Uri) -> PortResult<()> {
        Ok(())
    }
}

async fn keymaster_login() -> Result<String> {
    let client = OAuthClientBuilder::new(KEYMASTER_ID, SESSION_REDIRECT, SESSION_SCOPES.to_vec())
        .open_in_browser()
        .build()
        .context("building session OAuth client")?;
    let token = client.get_access_token_async().await.context("session login failed")?;
    Ok(token.access_token)
}
