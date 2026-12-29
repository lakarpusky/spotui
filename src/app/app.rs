//! The single application state and the only place it changes. Pure and
//! synchronous: `update` takes an Action and returns the Effects for the runtime
//! to perform.

use crate::app::action::Edit;
use crate::app::commands::{change_checked, keep_list, perform, remove_found};
use crate::app::edits::{add_playlist, already_in, edit_icon, edited};
use crate::app::filter::Sort;
use crate::app::loading::page_due;
use crate::app::loading::{next_background, next_covers, playlist_length_page};
use crate::app::model::LibraryMode;
use crate::app::model::Loadable;
use crate::app::model::{Album, Artist, Connection, Playlist, Track, Uri, LIKED_URI};
use crate::app::nav::Overlay;
use crate::app::nav::{Nav, Screen};
use crate::app::open::artist_page_mut;
use crate::app::playback::{
    connection_changed, playback_failed, player_at, preload_next, song_unavailable, track_ended,
};
use crate::app::player::Player;
#[cfg(test)]
use crate::app::ports::Page;
use crate::app::replies::{
    albums_loaded, artists_loaded, edited_during_recheck, liked_elsewhere, liked_now, playlists_loaded, rechecked,
    rechecked_list, releases_loaded, releases_peeked, songs_loaded, updated_page,
};
use crate::app::search::due_search;
use crate::app::search::search_loaded;
use crate::app::session::{restore, waiting_list, Pending, Session};
use crate::app::settings::{fit_width, Prefs, Settings};
use crate::app::store::Search;
use crate::app::store::{rows_at, with_cursor, Cursor, Listing, Paged, Rows, Store};
use crate::app::sync::search_terms;
use crate::app::sync::{batch_reply, next_update, once, read_liked, Sync};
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
    once(&mut state.sync, effects)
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
            batch_reply(&mut state.sync, &url, true);
            state.sync.cover_asks.insert(url, true);
            vec![]
        }
        LoadedCover(url, Some(cover)) => {
            batch_reply(&mut state.sync, &url, !cover.from_disk);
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
            fx.extend(page_due(state));
            fx.extend(next_update(&mut state.sync, state.changing));
            fx.extend(read_liked(&mut state.sync, state.changing));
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
            request_failed(state, &effect);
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
    let mut effects = sync::library(&mut state.store, LibraryMode::Playlists);
    effects.extend(restore(state, saved));
    once(&mut state.sync, effects)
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

impl App {
    pub fn playlists(&self) -> Rows<'_, Playlist> {
        rows_at(&self.store.playlists, self.nav.lib_cursors[LibraryMode::Playlists.index()])
    }

    pub fn artists(&self) -> Rows<'_, Artist> {
        rows_at(&self.store.artists, self.nav.lib_cursors[LibraryMode::Artists.index()])
    }

    pub fn albums(&self) -> Rows<'_, Album> {
        rows_at(&self.store.albums, self.nav.lib_cursors[LibraryMode::Albums.index()])
    }

    /// Change a library list and where its cursor is, together.
    pub fn edit_playlists<R>(&mut self, change: impl FnOnce(&mut Paged<Playlist>) -> R) -> R {
        with_cursor(&mut self.store.playlists, &mut self.nav.lib_cursors[LibraryMode::Playlists.index()], change)
    }

    pub fn edit_artists<R>(&mut self, change: impl FnOnce(&mut Paged<Artist>) -> R) -> R {
        with_cursor(&mut self.store.artists, &mut self.nav.lib_cursors[LibraryMode::Artists.index()], change)
    }

    pub fn edit_albums<R>(&mut self, change: impl FnOnce(&mut Paged<Album>) -> R) -> R {
        with_cursor(&mut self.store.albums, &mut self.nav.lib_cursors[LibraryMode::Albums.index()], change)
    }

    /// The track list on screen; empty when none is.
    pub fn songs(&self) -> &Listing<Track> {
        static NONE: Listing<Track> = Listing::empty();
        self.nav.list().and_then(|uri| self.store.get(uri)).unwrap_or(&NONE)
    }

    pub fn songs_mut(&mut self) -> Option<&mut Listing<Track>> {
        self.store.get_mut(self.nav.list()?)
    }

    pub fn track_cursor(&self) -> Cursor {
        self.nav.list().and_then(|uri| self.nav.cursors.get(uri)).copied().unwrap_or_default()
    }

    fn track_cursor_mut(&mut self) -> Option<&mut Cursor> {
        let uri = Uri::from(self.nav.list()?);
        Some(self.nav.cursors.entry(uri).or_default())
    }

    pub fn select_song(&mut self, at: usize) {
        if let Some(cursor) = self.track_cursor_mut() {
            cursor.selected = at;
        }
    }

    pub fn sort_songs_by(&mut self, sort: Option<Sort>) {
        if let Some(cursor) = self.track_cursor_mut() {
            cursor.sort = sort;
        }
    }

    /// A list on screen without a reply; under a stand-in address when none is open.
    #[cfg(test)]
    pub fn show_songs(&mut self, page: Page<Track>) {
        if self.nav.list().is_none() {
            self.nav.show_list("spotify:playlist:shown".into());
        }
        let uri = self.nav.list().expect("just shown").to_string();
        if self.store.get(&uri).is_none() {
            self.store.put(&uri, Listing::empty());
        }
        self.store.absorb(&uri, page);
    }

    /// The list on screen as it shows.
    pub fn rows(&self) -> Rows<'_, Track> {
        let Cursor { selected, sort } = self.track_cursor();
        Rows { list: self.songs(), selected, sort }
    }

    /// Change a list held and where its cursor is, together.
    pub fn edit_rows<R>(&mut self, uri: &str, change: impl FnOnce(&mut Paged<Track>) -> R) -> Option<R> {
        let list = self.store.get_mut(uri)?;
        let cursor = self.nav.cursors.entry(uri.into()).or_default();
        Some(with_cursor(list, cursor, change))
    }

    /// What an opened list told us: its song count, and its length once every
    /// song is loaded. 0 calls.
    pub fn opened_list_info(&self, uri: &str) -> Option<(u32, Option<Duration>)> {
        let on_screen = self.nav.list() == Some(uri);
        let list = if on_screen { self.songs() } else { self.store.held(uri)? };
        let complete = list.total > 0 && list.items.len() as u32 >= list.total;
        Some((list.total, complete.then(|| list.length())))
    }

    /// A list's name for display, from whatever is loaded: Liked Songs, the
    /// search, a playlist, album or artist. An album opened from search
    /// falls back to its tracks' album name while it's on screen.
    pub fn context_name(&self, uri: &str) -> Option<String> {
        if uri == LIKED_URI {
            return Some("Liked Songs".into());
        }
        if uri == "spotui:search" {
            return Some(match &self.search_query {
                Some(q) => format!("search “{q}”"),
                None => "search".into(),
            });
        }
        let named = |name: &str| Some(name.to_string());
        if let Some(p) = self.store.playlists.items.iter().find(|p| p.uri == uri) {
            return named(&p.name);
        }
        if let Some(a) = self.store.albums.items.iter().find(|a| a.uri == uri) {
            return named(&a.name);
        }
        if let Some(a) = self.store.artists.items.iter().find(|a| a.uri == uri) {
            return named(&a.name);
        }
        let shown = match &self.nav.screen {
            Screen::Artist(p) => Some(p),
            Screen::Tracks(_) | Screen::Settings { .. } => None,
        };
        for page in self.nav.pages.values().chain(shown) {
            if page.uri == uri {
                return Some(page.name.clone()).filter(|n| !n.is_empty());
            }
            if let Some(r) = self.store.discography(&page.uri).release(uri) {
                return named(&r.name);
            }
        }
        if uri.starts_with("spotify:album:") && self.nav.list() == Some(uri) {
            return self.songs().items.first().map(|t| t.album.clone()).filter(|a| !a.is_empty());
        }
        None
    }

    /// The library pane's width on screen. A small window shows less than was
    /// chosen, without forgetting it.
    pub fn library_width(&self) -> u16 {
        self.settings.lib_width.min(self.nav.lib_max)
    }

    /// Wider or narrower than what's shown. Pushing past what the window
    /// allows changes nothing.
    pub fn resize_library(&mut self, by: i32) {
        let shown = self.library_width();
        let next = fit_width(i32::from(shown) + by).min(self.nav.lib_max);
        if next != shown {
            self.settings.lib_width = next;
        }
    }
}

/// Only what waited for this request stops waiting; the rest is still on its way.
fn request_failed(state: &mut App, effect: &Effect) {
    match effect {
        Effect::FetchPlaylists { .. } => state.store.playlists.load_failed(),
        Effect::RecheckPlaylists | Effect::RecheckList { .. } => state.sync.recheck = None,
        // Still marked as changed, so `:refresh` or opening it reads it.
        Effect::UpdateTracks { context, .. } => state.sync.updates.retain(|u| u.uri != *context),
        Effect::FetchArtists { .. } => state.store.artists.load_failed(),
        Effect::FetchAlbums { .. } => state.store.albums.load_failed(),
        Effect::FetchTracks { context, offset } => {
            state.sync.fetching.remove(&(context.clone(), *offset));
            if state.nav.list() == Some(context.as_str()) {
                if let Some(list) = state.songs_mut() {
                    list.load_failed();
                }
                // Read for a sort: don't go on asking.
                if state.songs().has_more() {
                    state.sort_songs_by(None);
                }
                state.nav.set_finding(None);
            } else if let Some(list) = state.store.get_mut(context).filter(|l| l.next_offset() == *offset) {
                list.load_failed();
            }
            if state.player.context.as_ref() == Some(context) {
                state.player.queue.load_failed();
                // The song ended waiting for this page, so nothing plays now.
                if std::mem::take(&mut state.player.pending_advance) && state.player.transport.is_empty() {
                    state.player.transport.set_playing(false);
                }
            }
            state.player.pending_album.take_if(|(uri, _)| uri == context);
        }
        Effect::FetchReleases { uri, group, .. } => {
            if let Some((page, data)) = artist_page_mut(state, uri) {
                data.stop_loading(*group);
                // Read for a sort: don't go on asking.
                if !data.fully_loaded(page.filter) {
                    page.sort = None;
                }
            }
        }
        Effect::Search { query: q, cat, .. } => {
            if let Overlay::Search { category, query, .. } = &state.nav.overlay {
                let Search { results, loading_more, .. } = &mut state.store.search;
                if category == cat && search_terms(query) == *q {
                    *loading_more = false;
                    if matches!(results, Loadable::Loading) {
                        *results = Loadable::Failed;
                    }
                }
            }
        }
        Effect::ReadLiked { .. } => state.sync.liked_reading = None,
        Effect::Edit(Edit::Like(track) | Edit::Unlike(track)) => {
            state.own_likes.remove(&track.uri);
            state.changing = false;
        }
        Effect::Edit(_) | Effect::CreatePlaylist { .. } | Effect::ReadAdded(_) => state.changing = false,
        Effect::Login => state.web_login = WebLogin::Expired,
        Effect::FetchCover { url } => {
            batch_reply(&mut state.sync, url, true);
            state.sync.cover_asks.insert(url.clone(), true);
        }
        Effect::CheckSaved { uri } => {
            state.sync.checking.remove(uri);
            if state.pending_check.take_if(|e| e.uri() == uri).is_some() {
                state.changing = false;
            }
        }
        _ => {}
    }
}
