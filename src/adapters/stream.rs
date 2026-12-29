//! Playback is our own, through librespot's `Player`, not Spotify Connect: Spotify
//! drops a registered device while the official app is around, and every control
//! call then 404s.

use crate::adapters::login::{browser_log_in, browser_log_in_for_a_while, BrowserLogin};
use crate::adapters::storage::vault::Vault;
use crate::app::model::{Connection, Uri};
use crate::app::ports::{Player, PortError, PortResult};
use crate::app::settings::Settings;
use crate::app::Action;
use crate::timing;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use futures_util::stream::select_all;
use futures_util::StreamExt;
use librespot::core::authentication::Credentials;
use librespot::core::config::SessionConfig;
use librespot::core::dealer::protocol::PayloadValue;
use librespot::core::error::ErrorKind;
use librespot::core::session::Session;
use librespot::core::spotify_id::SpotifyId;
use librespot::core::SpotifyUri;
use librespot::metadata::audio::AudioItem;
use librespot::playback::audio_backend;
use librespot::playback::config::{AudioFormat, Bitrate, PlayerConfig};
use librespot::playback::mixer::{self, Mixer, MixerConfig};
use librespot::playback::player::{Player as LibrespotPlayer, PlayerEvent, PlayerEventChannel};
use librespot::protocol::authentication::AuthenticationType;
use protobuf::well_known_types::empty::Empty;
use protobuf::{Message, UnknownValueRef};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

/// librespot's keymaster id — the only client Spotify's access point accepts for
/// streaming. Accepts any 127.0.0.1 loopback redirect, so no app registration.
const KEYMASTER_ID: &str = "65b708073fc0480ea92a077233ca87bd";
const SESSION_REDIRECT: &str = "http://127.0.0.1:8888/login";
const SESSION_SCOPES: &[&str] = &["streaming", "user-read-email", "user-read-private"];

pub struct Controller {
    player: Arc<LibrespotPlayer>,
    mixer: Arc<dyn Mixer>,
    /// The streaming connection. Replaced whenever it drops.
    session: Mutex<Session>,
    vault: Arc<Vault>,
    /// One reconnect at a time.
    reconnecting: tokio::sync::Mutex<()>,
    /// The automatic attempts failed; only R tries again.
    gave_up: AtomicBool,
    /// Spotify rejected the saved login; R logs in again in the browser.
    needs_login: AtomicBool,
    /// R again: drop the browser login that's waiting for one started over.
    login_again: tokio::sync::Notify,
    /// It was dropped, and the one started over reports from here on.
    starting_over: AtomicBool,
    /// The song asked to play and when, until it sounds.
    asked: Mutex<Option<(Uri, Instant)>>,
    tx: UnboundedSender<Action>,
}

/// Seconds to wait before each automatic reconnect attempt (about 50s in
/// all) before telling the user.
const RETRY_DELAYS: [u64; 4] = [0, 5, 15, 30];

/// How long one connection attempt may take: librespot waits forever for an
/// answer to its login, and R can't help until the attempt ends.
const CONNECT_WAIT: Duration = Duration::from_secs(30);

const REASON_WAIT: Duration = Duration::from_secs(5);

const LOGIN_REJECTED: &str =
    "Spotify rejected the saved streaming login, so songs can't play. Press R to log in again in your browser.";

impl Controller {
    fn sounding(&self, track: &str) {
        let Ok(mut asked) = self.asked.lock() else { return };
        if let Some((_, since)) = asked.take_if(|(uri, _)| uri == track) {
            timing::took("song start, until it sounds", since.elapsed());
        }
    }

    fn session_lost(&self) -> bool {
        self.session.lock().map(|s| s.is_invalid()).unwrap_or(true)
    }

    /// Why a song didn't load, which the player doesn't say: true when Spotify
    /// has nothing to play for it here, false when loading it went wrong. Over
    /// the streaming connection, no Web API call.
    async fn not_on_spotify(&self, track: SpotifyUri) -> bool {
        let Some(session) = self.session.lock().ok().map(|s| s.clone()) else { return false };
        match tokio::time::timeout(REASON_WAIT, AudioItem::get_file(&session, track)).await {
            Ok(Ok(item)) => item.availability.is_err() || item.files.is_empty(),
            _ => false,
        }
    }

    fn report(&self, c: Connection) {
        let _ = self.tx.send(Action::Connection(c));
    }

    /// Give the player a new session. librespot can't reuse a closed one, so
    /// this logs in again with the saved credentials, or, when `allow_login`
    /// and Spotify rejected them, through the browser. Errors are messages
    /// for the user.
    async fn new_session(&self, allow_login: bool) -> Result<(), String> {
        let saved = self.vault.streaming().filter(|_| !self.needs_login.load(Relaxed));
        let credentials = match saved {
            Some(c) => c,
            None if allow_login => match self.browser_login().await {
                Ok(token) => Credentials::with_access_token(token),
                Err(e) => return Err(format!("The browser login didn't finish ({e:#}). Press R to try again.")),
            },
            None => return Err(LOGIN_REJECTED.into()),
        };
        let session = match connect(credentials).await {
            Ok(session) => session,
            Err(e) => {
                tracing::warn!(%e, "streaming connect failed");
                if e.kind == ErrorKind::PermissionDenied {
                    self.needs_login.store(true, Relaxed);
                    return Err(LOGIN_REJECTED.into());
                }
                return Err(format!(
                    "Can't reach Spotify's streaming servers ({e}), so songs can't play. Check your internet connection, then press R to reconnect."
                ));
            }
        };
        self.adopt(session);
        Ok(())
    }

    fn adopt(&self, session: Session) {
        self.vault.save_streaming(reusable_login(&session));
        self.needs_login.store(false, Relaxed);
        self.gave_up.store(false, Relaxed);
        listen_for_changes(session.clone(), self.tx.clone());
        self.player.set_session(session.clone());
        if let Ok(mut current) = self.session.lock() {
            let old = std::mem::replace(&mut *current, session);
            // Its push channel would go on trying to reconnect.
            tokio::spawn(async move { old.dealer().close().await });
        }
        tracing::info!("connected to Spotify streaming");
    }

    /// The connection made behind the first screen. It fails as one made before
    /// it does: a refused login opens the browser, anything else ends the app.
    async fn first_connection(&self, saved: Credentials) -> Result<()> {
        let _one_at_a_time = self.reconnecting.lock().await;
        let failed = |e: librespot::core::Error| anyhow!("session connect failed: {e}");
        let session = match connect(saved).await {
            Err(e) if e.kind == ErrorKind::PermissionDenied => {
                self.needs_login.store(true, Relaxed);
                let token = match self.browser_login().await {
                    Ok(token) => token,
                    // R: the login it starts takes over.
                    Err(_) if self.starting_over.swap(false, Relaxed) => return Ok(()),
                    Err(e) => return Err(e),
                };
                connect(Credentials::with_access_token(token)).await.map_err(failed)?
            }
            session => session.map_err(failed)?,
        };
        self.adopt(session);
        self.report(Connection::Online);
        Ok(())
    }

    /// Given up on after a while, or when R asks again.
    async fn browser_login(&self) -> Result<String> {
        self.report(Connection::LoggingIn);
        let login = browser_log_in_for_a_while(KEYMASTER_ID, SESSION_REDIRECT, SESSION_SCOPES, &self.login_again).await;
        match login.context("session login failed")? {
            BrowserLogin::Done(token) => return Ok(token.access_token),
            BrowserLogin::CalledOff => self.starting_over.store(true, Relaxed),
            BrowserLogin::Unanswered => {}
        }
        Err(anyhow!("no answer from the browser"))
    }

    /// After a drop (network, sleep, server restart): a few attempts, then
    /// explain what's wrong and wait for R.
    async fn recover(&self) {
        let _one_at_a_time = self.reconnecting.lock().await;
        // With no player left, a new session has nothing to play on.
        if !self.session_lost() || self.gave_up.load(Relaxed) || self.player.is_invalid() {
            return;
        }
        self.report(Connection::Reconnecting);
        let mut why = String::new();
        for delay in RETRY_DELAYS {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            match self.new_session(false).await {
                Ok(()) => return self.report(Connection::Online),
                Err(e) => why = e,
            }
            if self.needs_login.load(Relaxed) {
                break; // retrying the same rejected login can't help
            }
        }
        self.gave_up.store(true, Relaxed);
        self.report(Connection::Offline(why));
    }
}

/// The connection has no lifespan to renew: librespot keeps it alive with a
/// ping every 60s and notices a silent loss within 80s. So watch for the drop
/// and recover within seconds of it.
fn watch_connection(controller: &Arc<Controller>) {
    let weak = Arc::downgrade(controller);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Some(c) = weak.upgrade() else { break };
            c.recover().await;
        }
    });
}

async fn connect(credentials: Credentials) -> Result<Session, librespot::core::Error> {
    let _t = timing::start("streaming connect");
    let session = Session::new(SessionConfig::default(), None);
    match tokio::time::timeout(CONNECT_WAIT, session.connect(credentials, false)).await {
        Ok(connected) => connected.map(|()| session),
        Err(_) => Err(librespot::core::Error::deadline_exceeded("no answer")),
    }
}

/// What Spotify pushes when the library changes elsewhere, over the streaming
/// connection: no Web API call. Unofficial, like streaming itself.
fn listen_for_changes(session: Session, tx: UnboundedSender<Action>) {
    const PUSHED: [&str; 2] = ["hm://collection/collection/", "hm://playlist/v2/"];
    tokio::spawn(async move {
        let dealer = session.dealer();
        // Subscribed before the start, so nothing is missed.
        let subscribed: Result<Vec<_>, _> = PUSHED.iter().map(|uri| dealer.add_listen_for(*uri)).collect();
        let started = match subscribed {
            Ok(streams) => dealer.start().await.map(|()| select_all(streams)),
            Err(e) => Err(e),
        };
        let mut pushed = match started {
            Ok(pushed) => pushed,
            Err(e) => return tracing::warn!(%e, "no push channel"),
        };
        while let Some(message) = pushed.next().await {
            let PayloadValue::Raw(payload) = message.payload else { continue };
            if message.uri.starts_with("hm://collection/") {
                let songs = pushed_songs(&payload);
                if !songs.is_empty() {
                    let _ = tx.send(Action::LikedElsewhere(songs));
                }
            } else if message.uri.starts_with("hm://playlist/v2/playlist/")
                || message.uri.starts_with("hm://playlist/v2/user/")
            {
                // Not acted on until one of the user's own has been seen.
                let hex: String = payload.iter().map(|b| format!("{b:02x}")).collect();
                tracing::info!(uri = %message.uri, %hex, "playlist push");
            }
        }
    });
}

/// librespot would only panic later, on its player thread.
pub fn check_sound() -> Result<()> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let device = cpal::default_host().default_output_device();
    let usable = device
        .ok_or_else(|| "no device".to_string())
        .and_then(|d| d.default_output_config().map(drop).map_err(|e| e.to_string()));
    let Err(why) = usable else { return Ok(()) };
    tracing::error!(%why, "no sound output");
    Err(anyhow!(
        "spotui can't play sound: no working audio output was found.\n\n\
         Pick an output device in System Settings > Sound, then start spotui again."
    ))
}

/// With a saved login it connects behind the screen. Without one it logs in
/// through the browser, so it runs before the screen is taken.
pub async fn start(
    tx: UnboundedSender<Action>,
    settings: &Settings,
    vault: Arc<Vault>,
) -> Result<(Arc<Controller>, PlayerEventChannel, Connection)> {
    let saved = vault.streaming();
    let session = if saved.is_some() {
        // A stand-in until the connected one replaces it.
        Session::new(SessionConfig::default(), None)
    } else {
        let session = connect(Credentials::with_access_token(keymaster_login().await?))
            .await
            .map_err(|e| anyhow!("session connect failed: {e}"))?;
        vault.save_streaming(reusable_login(&session));
        listen_for_changes(session.clone(), tx.clone());
        session
    };

    let _t = timing::start("audio player setup");
    let backend = audio_backend::find(None).ok_or_else(|| anyhow!("no audio backend"))?;
    let mixer_fn = mixer::find(None).ok_or_else(|| anyhow!("no mixer"))?;
    let mixer = mixer_fn(MixerConfig::default()).map_err(|e| anyhow!("mixer init failed: {e}"))?;

    let player = LibrespotPlayer::new(
        PlayerConfig { bitrate: Bitrate::Bitrate320, ..Default::default() },
        session.clone(),
        mixer.get_soft_volume(),
        move || backend(None, AudioFormat::default()),
    );

    // It opens at half.
    mixer.set_volume(mixer_volume(settings.volume));

    let events = player.get_player_event_channel();
    let controller = Arc::new(Controller {
        player,
        mixer,
        session: Mutex::new(session),
        vault,
        reconnecting: tokio::sync::Mutex::new(()),
        gave_up: AtomicBool::new(false),
        needs_login: AtomicBool::new(false),
        login_again: tokio::sync::Notify::new(),
        starting_over: AtomicBool::new(false),
        asked: Mutex::new(None),
        tx,
    });
    watch_connection(&controller);
    let Some(saved) = saved else { return Ok((controller, events, Connection::Online)) };
    let first = controller.clone();
    tokio::spawn(async move {
        if let Err(e) = first.first_connection(saved).await {
            let _ = first.tx.send(Action::StartFailed(format!("{e:#}")));
        }
    });
    Ok((controller, events, Connection::Connecting))
}

/// `EndOfTrack` is what advances to the next song.
pub fn forward_player_events(mut events: PlayerEventChannel, tx: UnboundedSender<Action>, controller: Arc<Controller>) {
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let PlayerEvent::Playing { track_id, .. } = &event {
                controller.sounding(&track_id.to_string());
            }
            let action = match event {
                PlayerEvent::EndOfTrack { track_id, .. } => Some(Action::TrackEnded(track_id.to_string().into())),
                // The connection dropped: recover now. The reducer reloads
                // the track once it's back, instead of skipping through the list.
                PlayerEvent::Unavailable { .. } | PlayerEvent::Stopped { .. } if controller.session_lost() => {
                    let c = controller.clone();
                    tokio::spawn(async move { c.recover().await });
                    None
                }
                PlayerEvent::Unavailable { track_id, .. } => {
                    let (c, tx) = (controller.clone(), tx.clone());
                    // On the side: it may be the next song, with this one still playing.
                    tokio::spawn(async move {
                        let uri = track_id.to_string();
                        let _ = tx.send(if c.not_on_spotify(track_id).await {
                            Action::Unavailable(uri.into())
                        } else {
                            Action::PlaybackFailed(uri.into(), "the song couldn't be loaded".into())
                        });
                    });
                    None
                }
                PlayerEvent::Stopped { track_id, .. } => {
                    Some(Action::PlaybackFailed(track_id.to_string().into(), "playback stopped".into()))
                }
                PlayerEvent::Playing { track_id, position_ms, .. }
                | PlayerEvent::Paused { track_id, position_ms, .. }
                | PlayerEvent::PositionCorrection { track_id, position_ms, .. } => {
                    Some(Action::PlayerAt(track_id.to_string().into(), Duration::from_millis(position_ms.into())))
                }
                PlayerEvent::TimeToPreloadNextTrack { .. } => Some(Action::PreloadNext),
                _ => None,
            };
            if let Some(action) = action {
                if tx.send(action).is_err() {
                    return;
                }
            }
        }
        // Its thread crashed: no sound device to open, say.
        tracing::error!("the player stopped working");
        controller.report(Connection::NoSound);
    });
}

/// What Spotify gave the session to log in with next time, without a browser.
fn reusable_login(session: &Session) -> Credentials {
    Credentials {
        username: Some(session.username()),
        auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
        auth_data: session.auth_data(),
    }
}

/// 0..=100 on the mixer's own scale.
fn mixer_volume(percent: u8) -> u16 {
    (u32::from(percent) * u32::from(u16::MAX) / 100) as u16
}

fn track_id(uri: &str) -> Option<SpotifyId> {
    SpotifyId::from_base62(uri.strip_prefix("spotify:track:")?).ok()
}

#[async_trait]
impl Player for Controller {
    async fn play(&self, _context: &Uri, track: &Uri, position_ms: u32, paused: bool) -> PortResult<()> {
        // A local file, say: skipped like any song that can't play.
        let Some(id) = track_id(track) else {
            let _ = self.tx.send(Action::Unavailable(track.clone()));
            return Ok(());
        };
        self.connected()?;
        if let Ok(mut asked) = self.asked.lock() {
            *asked = (!paused).then(|| (track.clone(), Instant::now()));
        }
        self.player.load(SpotifyUri::Track { id }, !paused, position_ms);
        Ok(())
    }
    async fn preload(&self, track: &Uri) -> PortResult<()> {
        if let Some(id) = track_id(track) {
            self.player.preload(SpotifyUri::Track { id });
        }
        Ok(())
    }
    async fn pause(&self) -> PortResult<()> {
        self.player.pause();
        Ok(())
    }
    async fn resume(&self) -> PortResult<()> {
        self.connected()?;
        self.player.play();
        Ok(())
    }
    async fn seek(&self, position_ms: u32) -> PortResult<()> {
        self.player.seek(position_ms);
        Ok(())
    }
    async fn set_volume(&self, volume: u8) -> PortResult<()> {
        self.mixer.set_volume(mixer_volume(volume));
        Ok(())
    }
    /// R: a fresh session now, even if the current one looks alive.
    async fn reconnect(&self) -> PortResult<()> {
        self.login_again.notify_waiters();
        let _one_at_a_time = self.reconnecting.lock().await;
        self.report(Connection::Reconnecting);
        match self.new_session(true).await {
            Ok(()) => self.report(Connection::Online),
            Err(why) => {
                self.gave_up.store(true, Relaxed);
                if !self.starting_over.swap(false, Relaxed) {
                    self.report(Connection::Offline(why));
                }
            }
        }
        Ok(())
    }
}

impl Controller {
    /// A dropped connection is being recovered; the reducer replays the track
    /// once it's back, so a call that races the drop just fails.
    fn connected(&self) -> PortResult<()> {
        if self.session_lost() {
            return Err(PortError::Network("lost the connection to Spotify".into()));
        }
        Ok(())
    }
}

async fn keymaster_login() -> Result<String> {
    let token = browser_log_in(KEYMASTER_ID, SESSION_REDIRECT, SESSION_SCOPES).await;
    Ok(token.context("session login failed")?.access_token)
}

/// Spotify's protobuf here is undocumented, so it's read as an empty message:
/// every field is kept as an unknown one.
///
/// The songs in a collection push: each item (field 1) holds its kind (field 1,
/// 0 for a song) and its id (field 2). Anything else in it is skipped.
pub fn pushed_songs(payload: &[u8]) -> Vec<Uri> {
    let Ok(push) = Empty::parse_from_bytes(payload) else { return vec![] };
    push.unknown_fields()
        .iter()
        .filter_map(|field| match field {
            (1, UnknownValueRef::LengthDelimited(item)) => pushed_song(item),
            _ => None,
        })
        .collect()
}

fn pushed_song(item: &[u8]) -> Option<Uri> {
    let item = Empty::parse_from_bytes(item).ok()?;
    let (mut kind, mut id) = (0, None);
    for field in item.unknown_fields().iter() {
        match field {
            (1, UnknownValueRef::Varint(k)) => kind = k,
            (2, UnknownValueRef::LengthDelimited(raw)) => id = SpotifyId::from_raw(raw).ok(),
            _ => {}
        }
    }
    if kind != 0 {
        return None;
    }
    Some(format!("spotify:track:{}", id?.to_base62().ok()?).into())
}
