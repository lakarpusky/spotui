//! The single application state. Owned by the event loop; nothing mutates it
//! except the reducer. The UI borrows it immutably to draw.

use crate::app::action::Edit;
use crate::app::model::{Album, Artist, Connection, Playback, Playlist, Track, Uri, LIKED_URI};
use crate::app::nav::filter::Sort;
use crate::app::nav::{LibraryMode, Nav, Screen};
use crate::app::session::Pending;
use crate::app::settings::{fit_width, CoverEra, Settings, ViewMode};
use crate::app::store::{rows_at, with_cursor, Cursor, Listing, Paged, Rows, Store};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

#[cfg(test)]
use crate::app::ports::Page;

/// What the player holds. An ended or failed song can't be resumed, only loaded again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Deck {
    #[default]
    Empty,
    /// Asked for, no sound yet.
    Loading,
    Loaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebLogin {
    Good,
    Expired,
    /// Waiting for the user there.
    InBrowser,
    /// The Client ID itself: only a restart asks for another.
    ClientRefused,
}

/// The one background job in flight. A job can take several calls.
#[derive(Clone, Debug, PartialEq)]
pub enum Background {
    PlaylistLength { uri: Uri, offset: u32, sum: Duration },
}

#[derive(Debug, Default)]
pub struct Recheck {
    /// The library was edited here meanwhile, so the answer may be from before.
    pub edited: bool,
}

/// A list that changed in another app, read again page by page.
pub struct Update {
    pub uri: Uri,
    pub new: Listing<Track>,
    /// Not asked for with `:refresh`, so nothing is said.
    pub quiet: bool,
}

/// The read of Liked Songs on its way after a push.
pub struct LikedReading {
    pub songs: Vec<Uri>,
    /// The library was edited here meanwhile, so the answer may be from before.
    pub crossed: bool,
}

impl Update {
    /// From the first page, once the one on its way is in.
    pub fn restart(&mut self) {
        let loading = self.new.loading;
        self.new = Listing { loading, outdated: loading.then_some(0), ..Listing::empty() };
    }
}

/// How the open `:` command is being entered.
#[derive(Clone, Copy, Debug, Default)]
pub struct Typing {
    keys: u32,
    /// Waits between keys, each counted up to `PAUSE`.
    waited: Duration,
}

impl Typing {
    /// A key every 40 ms is 300 words a minute: no hand keeps that up.
    const HAND: Duration = Duration::from_millis(40);
    /// So one long pause can't make up for keys that come all at once.
    const PAUSE: Duration = Duration::from_millis(100);

    pub fn key(&mut self, waited: Duration) {
        self.keys += 1;
        self.waited += waited.min(Self::PAUSE);
    }

    pub fn by_machine(self) -> bool {
        self.waited < Self::HAND * self.keys
    }
}

pub struct AppState {
    pub nav: Nav,

    /// The library pane's width (columns), resizable.
    pub lib_width: u16,
    pub track_view: ViewMode,
    pub artist_view: ViewMode,
    pub cover_era: CoverEra,
    /// The track list's columns that can be hidden (`:col`).
    pub album_column: bool,
    pub time_column: bool,

    /// `:refresh` is asking what changed in other apps.
    pub recheck: Option<Recheck>,
    /// Read again in the background, the first one now.
    pub updates: VecDeque<Update>,
    pub background: Option<Background>,

    /// The query whose results are the `spotui:search` track list.
    pub search_query: Option<String>,
    /// When the search box's query goes out: pushed back by every edit and sent
    /// by `Tick` once typing pauses, so a query costs one call, not one per key.
    pub search_due: Option<Instant>,
    /// When the resting cursor's next page is asked for, and for which list
    /// (`rest_then_page`).
    pub page_due: Option<(Instant, u8)>,
    /// Every track list seen (`songs()` is the one on screen).
    pub store: Store,
    /// What plays next: the list playback was started from, kept apart from
    /// the list on screen so browsing never changes it.
    pub playing_context: Option<Uri>,
    /// The playing list's name, saved when playback starts, so it's right
    /// even after browsing away (search results, an album from search).
    pub playing_name: Option<String>,
    /// `selected` is the song playing.
    pub play_queue: Paged<Track>,
    /// The Esc trail playback started from, restored by `g`.
    pub playing_back: Vec<Uri>,
    /// Tracks that failed to load in a row. Playback stops at a limit instead
    /// of running through the whole list (e.g. while offline).
    pub failed_in_row: u8,
    /// The current song has had its second try.
    pub retried: bool,
    pub deck: Deck,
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
    /// Play once the stream is back: it was playing when it dropped, or a
    /// track was started meanwhile.
    pub resume_on_reconnect: bool,

    /// Covers on their way (false) or that failed (true): neither is asked for
    /// again. Failures are forgotten when an artist page opens or a song starts.
    pub cover_asks: HashMap<Uri, bool>,
    /// The artist page's covers being fetched now; the next few wait for them.
    pub cover_batch: HashSet<Uri>,
    /// No new batch before this, after one that downloaded something.
    pub cover_due: Option<Instant>,
    pub queue: Vec<Track>,

    /// When true, the next successful LoadedTracks should immediately advance
    /// to the first newly loaded track (used when Next/EndOfTrack hits the
    /// page boundary).
    pub pending_advance: bool,
    /// Album picked to play (Ctrl+Enter), waiting for its tracks, with the
    /// Esc trail it was picked from.
    pub pending_album: Option<(Uri, Vec<Uri>)>,
    /// Track pages asked for and not answered yet: (list, offset).
    pub fetching: HashSet<(Uri, u32)>,

    /// Shuffled play order of the play queue (indices).
    /// Empty when shuffle is off. Rebuilt on toggle; new pages join what's to come.
    pub shuffle_order: Vec<usize>,
    pub shuffle_cursor: usize,
    /// The queue's order when it was started from a sorted list; empty otherwise.
    pub play_order: Vec<usize>,
    /// For shuffling.
    pub rng: fastrand::Rng,

    pub playback: Playback,
    pub last_sync: Instant,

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
    /// Songs changed elsewhere, waiting for Liked Songs to be read.
    pub liked_pushed: Vec<Uri>,
    pub liked_reading: Option<LikedReading>,
    /// The last change came from a paste or script: until one is typed by
    /// hand, no other of those goes out.
    pub batch: bool,
    /// A change waiting for Spotify to say whether it's in the library: an
    /// album to remove, a song to like.
    pub pending_check: Option<Edit>,
    /// Albums whose saved check is on its way.
    pub checking: HashSet<Uri>,
    /// When `:refresh` last went out: it's allowed every 30 s.
    pub refreshed_at: Option<Instant>,
    /// Quit was asked for while a library change was on its way.
    pub quitting: Option<Instant>,
    pub should_quit: bool,
    /// `:logout`: once spotui has stopped, the saved logins go.
    pub logout: bool,
    /// Parts of the last session still waiting for a reply.
    pub pending: Pending,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            nav: Nav::new(fit_width(i32::MAX)),
            lib_width: 26,
            track_view: ViewMode::List,
            artist_view: ViewMode::Grid,
            cover_era: CoverEra::default(),
            album_column: true,
            time_column: true,
            recheck: None,
            updates: VecDeque::new(),
            background: None,
            search_query: None,
            search_due: None,
            page_due: None,
            store: Store::default(),
            playing_context: None,
            play_queue: Paged::default(),
            failed_in_row: 0,
            retried: false,
            playing_name: None,
            deck: Deck::Empty,
            connection: Connection::Online,
            start_failed: None,
            start_over: false,
            web_login: WebLogin::Good,
            reconnected_at: None,
            stream_failing: false,
            resume_on_reconnect: false,
            cover_asks: HashMap::new(),
            cover_batch: HashSet::new(),
            cover_due: None,
            queue: Vec::new(),
            pending_advance: false,
            pending_album: None,
            fetching: HashSet::new(),
            playing_back: Vec::new(),
            shuffle_order: Vec::new(),
            shuffle_cursor: 0,
            play_order: Vec::new(),
            rng: fastrand::Rng::new(),
            playback: Playback { volume: 100, ..Default::default() },
            last_sync: Instant::now(),
            last_error: None,
            retrying: Vec::new(),
            error_at: Instant::now(),
            notice: None,
            changing: false,
            own_likes: HashSet::new(),
            liked_pushed: Vec::new(),
            liked_reading: None,
            batch: false,
            pending_check: None,
            checking: HashSet::new(),
            refreshed_at: None,
            quitting: None,
            should_quit: false,
            logout: false,
            pending: Pending::default(),
        }
    }

    pub fn with_settings(settings: Settings) -> Self {
        let mut state = Self::new();
        state.playback.volume = settings.volume;
        state.playback.shuffle = settings.shuffle;
        state.playback.repeat = settings.repeat;
        state.lib_width = settings.lib_width;
        state.track_view = settings.track_view;
        state.artist_view = settings.artist_view;
        state.album_column = settings.album_column;
        state.time_column = settings.time_column;
        state.cover_era = settings.cover_era;
        state
    }

    pub fn settings(&self) -> Settings {
        Settings {
            volume: self.playback.volume,
            shuffle: self.playback.shuffle,
            repeat: self.playback.repeat,
            lib_width: self.lib_width,
            track_view: self.track_view,
            artist_view: self.artist_view,
            album_column: self.album_column,
            time_column: self.time_column,
            cover_era: self.cover_era,
        }
    }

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
        let uri = self.nav.list()?.to_string();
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
        let cursor = self.nav.cursors.entry(uri.to_string()).or_default();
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

    /// An album saved or an artist followed, as far as anything here says.
    pub fn in_library(&self, uri: &str) -> bool {
        self.library_says(uri) == Some(true)
    }

    /// The same, `None` when nothing here can tell: not checked this session,
    /// and its list isn't fully loaded.
    pub fn library_says(&self, uri: &str) -> Option<bool> {
        if let Some(saved) = self.store.saved.get(uri) {
            return Some(*saved);
        }
        // For a song, no library list answers: `reducer::liked_says` reads Liked Songs.
        if uri.starts_with("spotify:track:") {
            return None;
        }
        let (listed, complete) = if uri.starts_with("spotify:artist:") {
            let l = &self.store.artists;
            (l.items.iter().any(|a| a.uri == uri), !l.items.is_empty() && !l.has_more())
        } else {
            let l = &self.store.albums;
            (l.items.iter().any(|a| a.uri == uri), !l.items.is_empty() && !l.has_more())
        };
        if listed {
            Some(true)
        } else {
            complete.then_some(false)
        }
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
        self.lib_width.min(self.nav.lib_max)
    }

    /// Wider or narrower than what's shown. Pushing past what the window
    /// allows changes nothing.
    pub fn resize_library(&mut self, by: i32) {
        let shown = self.library_width();
        let next = fit_width(i32::from(shown) + by).min(self.nav.lib_max);
        if next != shown {
            self.lib_width = next;
        }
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
        (self.display_progress().as_secs(), self.reconnect_wait().map(|left| left.as_secs()), message)
    }

    /// Progress to show = last known progress + time since the last push while
    /// there's sound, clamped to track length. Keeps the bar moving between playback events
    /// without the reducer doing clock math.
    pub fn display_progress(&self) -> Duration {
        if !self.playback.is_playing || self.deck != Deck::Loaded {
            return self.playback.progress;
        }
        let p = self.playback.progress + self.last_sync.elapsed();
        match &self.playback.track {
            Some(t) => p.min(t.duration),
            None => p,
        }
    }
}
