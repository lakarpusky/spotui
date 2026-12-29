//! The single application state and the only place it changes. Pure and
//! synchronous: `update` takes an Action and returns the Effects for the runtime
//! to perform.

use crate::app::action::Edit;
use crate::app::commands::changes::{change_checked, keep_list, remove_found};
use crate::app::commands::perform;
use crate::app::model::{Connection, Uri};
use crate::app::nav::cursor::cursor;
use crate::app::nav::search::search_loaded;
use crate::app::nav::{LibraryMode, Nav};
use crate::app::player::transport::{
    connection_changed, playback_failed, player_at, preload_next, song_unavailable, track_ended,
};
use crate::app::player::Player;
use crate::app::session::{restore, waiting_list, Pending, Session};
use crate::app::settings::{fit_width, Prefs, Settings};
use crate::app::store::edits::{add_playlist, already_in, edit_icon, edited};
use crate::app::store::pages::{
    albums_loaded, artists_loaded, edited_during_recheck, liked_elsewhere, liked_now, playlists_loaded, rechecked,
    rechecked_list, releases_loaded, releases_peeked, songs_loaded, updated_page,
};
use crate::app::store::Store;
use crate::app::sync::{
    batch_reply, due_search, next_background, next_covers, next_update, once, page_in, playlist_length_page,
    read_liked, Sync,
};
use crate::app::{model, sync, Action, Effect};
use std::collections::HashSet;
use std::time::{Duration, Instant};

pub(in crate::app) const ERROR_TTL: Duration = Duration::from_secs(8);

/// How long quitting waits for a library change on its way.
pub(in crate::app) const QUIT_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebLogin {
    Good,
    Expired,
    /// Waiting for the user there.
    InBrowser,
    /// The Client ID itself: only a restart asks for another.
    ClientRefused,
}

pub struct App {
    pub sync: Sync,
    pub player: Player,
    pub settings: Prefs,
    pub nav: Nav,

    /// The query whose results are the `spotui:search` track list.
    pub search_query: Option<String>,
    /// Every track list seen (`songs()` is the one on screen).
    pub store: Store,
    pub connection: Connection,
    /// Why the app is ending before it could play.
    pub start_failed: Option<String>,
    /// The app is closing to log in as a start does.
    pub start_over: bool,
    /// The Web API's login, apart from the stream's.
    pub web_login: WebLogin,
    /// When R last went out.
    pub reconnected_at: Option<Instant>,
    /// Songs keep failing though the connection looks fine.
    pub stream_failing: bool,

    pub last_error: Option<String>,
    /// What to say of each call being tried again, newest last.
    pub retrying: Vec<(u64, String)>,
    /// When `last_error` or `notice` was set; hidden after `ERROR_TTL`.
    pub error_at: Instant,
    /// A confirmation (`:like` …): its action icon and text. An error replaces it.
    pub notice: Option<(&'static str, String)>,
    /// A library change is on its way: no other goes out until it's answered.
    pub changing: bool,
    /// Songs liked or unliked here: Spotify pushes them back, already applied.
    pub own_likes: HashSet<Uri>,
    /// The last change came from a paste or script: until one is typed by
    /// hand, no other of those goes out.
    pub batch: bool,
    /// A change waiting for Spotify to say whether it's in the library: an
    /// album to remove, a song to like.
    pub pending_check: Option<Edit>,
    /// Quit was asked for while a library change was on its way.
    pub quitting: Option<Instant>,
    pub should_quit: bool,
    /// `:logout`: once spotui has stopped, the saved logins go.
    pub logout: bool,
    /// Parts of the last session still waiting for a reply.
    pub pending: Pending,
}

impl App {
    pub fn new() -> Self {
        Self {
            nav: Nav::new(fit_width(i32::MAX)),
            player: Player::default(),
            sync: Sync::default(),
            settings: Prefs::default(),
            search_query: None,
            store: Store::default(),
            connection: Connection::Online,
            start_failed: None,
            start_over: false,
            web_login: WebLogin::Good,
            reconnected_at: None,
            stream_failing: false,
            last_error: None,
            retrying: Vec::new(),
            error_at: Instant::now(),
            notice: None,
            changing: false,
            own_likes: HashSet::new(),
            batch: false,
            pending_check: None,
            quitting: None,
            should_quit: false,
            logout: false,
            pending: Pending::default(),
        }
    }

    pub fn with_settings(settings: Settings) -> Self {
        let Settings {
            volume,
            shuffle,
            repeat,
            lib_width,
            track_view,
            artist_view,
            album_column,
            time_column,
            cover_era,
        } = settings;
        let mut state = Self::new();
        (state.player.volume, state.player.shuffle, state.player.repeat) = (volume, shuffle, repeat);
        state.settings = Prefs { lib_width, track_view, artist_view, album_column, time_column, cover_era };
        state
    }

    pub fn settings(&self) -> Settings {
        let Prefs { lib_width, track_view, artist_view, album_column, time_column, cover_era } = self.settings;
        let Player { volume, shuffle, repeat, .. } = self.player;
        Settings { volume, shuffle, repeat, lib_width, track_view, artist_view, album_column, time_column, cover_era }
    }

    /// R can help: the Web API login was refused, or the stream needs it.
    pub fn needs_reconnect(&self) -> bool {
        self.login_needs_reconnect() || self.stream_needs_reconnect()
    }

    pub fn login_needs_reconnect(&self) -> bool {
        matches!(self.web_login, WebLogin::Expired | WebLogin::InBrowser)
    }

    /// A fresh connection can help, and none is on its way.
    pub fn stream_needs_reconnect(&self) -> bool {
        match self.connection {
            Connection::Online => self.stream_failing,
            Connection::Connecting | Connection::Reconnecting | Connection::NoSound => false,
            Connection::LoggingIn | Connection::Offline(_) => true,
        }
    }

    /// Between two R, however the first one went.
    pub const RECONNECT_EVERY: Duration = Duration::from_secs(30);

    /// How long until R may be used again; `None` when it may.
    pub fn reconnect_wait(&self) -> Option<Duration> {
        let left = Self::RECONNECT_EVERY.checked_sub(self.reconnected_at?.elapsed())?;
        Some(left).filter(|left| !left.is_zero())
    }

    pub fn can_reconnect(&self) -> bool {
        self.needs_reconnect() && self.reconnect_wait().is_none()
    }

    /// What on screen changes by time alone: the song's second, R's countdown and
    /// whether a message is still up. A tick that leaves it as last drawn draws
    /// nothing, so anything new that moves with time belongs here.
    pub fn clock(&self) -> (u64, Option<u64>, bool) {
        let message = self.last_error.is_some() || self.notice.is_some();
        (self.player.display_progress().as_secs(), self.reconnect_wait().map(|left| left.as_secs()), message)
    }
}

pub fn update(state: &mut App, action: Action) -> Vec<Effect> {
    let mut effects = event(state, action);
    // Whatever moved the cursor or changed what's shown.
    effects.extend(next_covers(state));
    once(state, effects)
}

/// A reply, a player or system event, or what the last draw measured.
pub(in crate::app) fn event(state: &mut App, action: Action) -> Vec<Effect> {
    use Action::*;
    match action {
        Do(intent) => perform(state, intent),
        Layout { library_max, one_pane } => {
            state.nav.lib_max = library_max;
            state.nav.one_pane = one_pane;
            vec![]
        }
        ArtistColumns(n) => {
            state.nav.artist_cols = n.max(1);
            vec![]
        }
        KeyAfter(waited) => {
            state.nav.typing.key(waited);
            vec![]
        }
        LoadedPlaylists(p) => playlists_loaded(state, p),
        LoadedArtists(p) => artists_loaded(state, p),
        LoadedAlbums(p) => albums_loaded(state, p),
        PeekedReleases(found) => releases_peeked(state, found),
        LoadedReleases(uri, group, releases) => releases_loaded(state, uri, group, releases),
        LoadedTracks(ctx, p) => songs_loaded(state, ctx, p),
        LoadedSearch { query, cat, offset, page } => search_loaded(state, query, cat, offset, page),
        Rechecked(p) => rechecked(state, p),
        RecheckedList(uri, now) => rechecked_list(state, uri, now),
        UpdatedTracks(uri, p) => updated_page(state, uri, p),
        LikedElsewhere(songs) => liked_elsewhere(state, songs),
        LikedNow(now) => liked_now(state, *now),
        LoadedPlaylistLengths { uri, offset, page } => playlist_length_page(state, uri, offset, page),
        LoadedCover(url, None) => {
            batch_reply(state, &url, true);
            state.sync.cover_asks.insert(url, true);
            vec![]
        }
        LoadedCover(url, Some(cover)) => {
            batch_reply(state, &url, !cover.from_disk);
            state.sync.cover_asks.remove(&url);
            state.store.covers.put(url, cover);
            vec![]
        }
        TrackEnded(uri) => track_ended(state, uri),
        PlayerAt(uri, position) => player_at(state, uri, position),
        PlaybackFailed(uri, msg) => playback_failed(state, uri, msg),
        PreloadNext => preload_next(state),
        // Starting over meets it as any start does. Not in the middle of a song.
        SavedLoginRefused { client } if state.player.is_playing() => {
            event(state, if client { Action::ClientRefused } else { Action::LoginExpired })
        }
        SavedLoginRefused { .. } => {
            state.start_over = true;
            state.should_quit = true;
            vec![]
        }
        StartFailed(why) => {
            state.start_failed = Some(why);
            quit(state)
        }
        // Only a restart helps then, whatever a reconnect on its way comes to.
        Connection(_) if state.connection == model::Connection::NoSound => vec![],
        Connection(c) => connection_changed(state, c),
        LoginExpired => {
            if state.web_login == WebLogin::Good {
                state.web_login = WebLogin::Expired;
            }
            vec![]
        }
        ClientRefused => {
            state.web_login = WebLogin::ClientRefused;
            vec![]
        }
        LoggedIn => {
            state.web_login = WebLogin::Good;
            state.last_error = None;
            vec![]
        }
        Unavailable(uri) => song_unavailable(state, uri),
        Tick => {
            if state.error_at.elapsed() >= ERROR_TTL {
                state.last_error = None;
                state.notice = None;
            }
            if state.quitting.is_some_and(|since| !state.changing || since.elapsed() >= QUIT_WAIT) {
                state.should_quit = true;
            }
            let mut fx = due_search(state);
            if let Some((_, list)) = state.sync.page_due.take_if(|(due, _)| Instant::now() >= *due) {
                // Not for another list the keys have moved to since.
                if list == cursor(state).0 {
                    fx.extend(page_in(state));
                }
            }
            fx.extend(next_update(state));
            fx.extend(read_liked(state));
            fx.extend(next_background(state));
            fx
        }
        Edited(edit) => edited(state, edit),
        AlreadyAdded(edit) => {
            state.changing = false;
            if let Edit::Add { playlist, track } = &edit {
                set_notice(state, edit_icon(&edit), already_in(track, playlist));
            }
            vec![]
        }
        ReadAdded(lookup, all) => {
            state.changing = false;
            let found = lookup.found_in(&all);
            let mut fx = keep_list(state, &lookup, all);
            fx.extend(remove_found(state, &lookup, found));
            fx
        }
        CheckedSaved(uri, saved) => {
            state.sync.checking.remove(&uri);
            // An edit since then knows better.
            if let Some(saved) = saved {
                state.store.saved.entry(uri.clone()).or_insert(saved);
            }
            change_checked(state, &uri)
        }
        CreatedPlaylist(p) => {
            state.changing = false;
            edited_during_recheck(state);
            // It has no songs yet, so its length needs no call.
            state.store.playlist_lengths.put(&p.uri, Some(Duration::ZERO));
            set_notice(state, "+", format!("Created “{}”", p.name));
            add_playlist(state, p);
            vec![]
        }
        // The background lane's failures are never shown.
        PortFailed(Effect::FetchPlaylistLengths { uri, offset }, _) => playlist_length_page(state, uri, offset, None),
        Retrying(id, said) => {
            state.retrying.retain(|(call, _)| *call != id);
            if let Some(said) = said {
                // Newer than whatever is up.
                state.last_error = None;
                state.notice = None;
                state.retrying.push((id, said));
            }
            vec![]
        }
        PortFailed(effect, msg) => {
            sync::failed(state, &effect);
            set_error(state, msg);
            match effect {
                Effect::FetchPlaylists { .. } => waiting_list(state),
                _ => vec![],
            }
        }
        // Unlike a second Ctrl+C, another one from the system doesn't cut the wait short.
        Terminate if state.quitting.is_some() => vec![],
        Terminate => quit(state),
    }
}

pub fn bootstrap_effects(state: &mut App, saved: Session) -> Vec<Effect> {
    // The playlists always: other library lists only if the last session showed one.
    let mut effects = sync::library(state, LibraryMode::Playlists);
    effects.extend(restore(state, saved));
    once(state, effects)
}

/// At once, unless a library change is on its way: that would be lost. Asked
/// again, it doesn't wait.
pub(in crate::app) fn quit(state: &mut App) -> Vec<Effect> {
    if state.changing && state.quitting.is_none() {
        state.quitting = Some(Instant::now());
        let text = if state.logout {
            "Finishing your last change, then logging out. Press Ctrl+C to log out now."
        } else {
            "Finishing your last change. Press Ctrl+C to quit now."
        };
        set_notice(state, "…", text.into());
    } else {
        state.should_quit = true;
    }
    vec![]
}

pub(in crate::app) fn set_error(state: &mut App, msg: String) {
    let msg = if msg.trim().is_empty() { "Something went wrong, and Spotify gave no details.".into() } else { msg };
    state.last_error = Some(msg);
    state.notice = None;
    state.error_at = Instant::now();
}

pub(in crate::app) fn set_notice(state: &mut App, icon: &'static str, msg: String) {
    state.notice = Some((icon, msg));
    state.last_error = None;
    state.error_at = Instant::now();
}

pub(in crate::app) fn fail(state: &mut App, msg: &str) -> Vec<Effect> {
    set_error(state, msg.into());
    vec![]
}
