//! The single application state. Owned by the event loop; nothing mutates it
//! except the reducer. The UI borrows it immutably to draw.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::model::{
    Album, Artist, ArtistProfile, Connection, Cover, Loadable, Playback, Playlist, Release, ReleaseKind, SearchCategory, Track, Uri,
};
use super::ports::Page;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Library,
    Tracks,
    NowPlaying,
}

/// What the library pane is showing. One pane, three modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryMode {
    #[default]
    Playlists,
    Artists,
    Albums,
}

impl LibraryMode {
    const ORDER: [Self; 3] = [Self::Playlists, Self::Artists, Self::Albums];

    /// The list `dir` steps away, wrapping: what `[` and `]` switch to.
    pub fn step(self, dir: i32) -> Self {
        let i = Self::ORDER.iter().position(|m| *m == self).unwrap_or(0) as i32;
        Self::ORDER[(i + dir).rem_euclid(Self::ORDER.len() as i32) as usize]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Playlists => "Playlists",
            Self::Artists => "Artists",
            Self::Albums => "Albums",
        }
    }
}

impl Pane {
    pub fn next(self) -> Self {
        match self {
            Self::Library => Self::Tracks,
            Self::Tracks => Self::NowPlaying,
            Self::NowPlaying => Self::Library,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Overlay {
    None,
    Search {
        query: String,
        category: SearchCategory,
        results: Loadable<crate::app::model::SearchResults>,
        selected: usize,
        /// Results the search has in total (loaded lazily, a page at a time).
        total: u32,
        /// Raw results consumed so far, repeats included: the next page's offset.
        fetched: u32,
        loading_more: bool,
    },
    Command {
        input: String,
    },
}

/// A lazily-paged list: what's loaded, where the cursor is, how much remains.
pub struct Paged<T> {
    pub items: Vec<T>,
    pub selected: usize,
    pub total: u32,
    pub loading: bool,
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self { items: Vec::new(), selected: 0, total: 0, loading: false }
    }
}

impl<T> Paged<T> {
    pub fn absorb(&mut self, page: Page<T>) {
        self.items.extend(page.items);
        self.total = page.total;
        self.loading = false;
    }

    pub fn has_more(&self) -> bool {
        (self.items.len() as u32) < self.total
    }

    /// True when the cursor is within `margin` of the loaded end — the cue to
    /// page in more.
    pub fn near_end(&self, margin: usize) -> bool {
        self.selected + margin >= self.items.len()
    }

    pub fn move_by(&mut self, delta: i32) {
        self.selected = step(self.selected, self.items.len(), delta, !self.has_more());
    }

    /// Near the loaded end, with more to fetch and no fetch in flight.
    pub fn wants_more(&self, margin: usize) -> bool {
        self.has_more() && !self.loading && self.near_end(margin)
    }
}

/// What the main panel shows.
#[derive(Default)]
pub enum View {
    #[default]
    Tracks,
    Artist(ArtistPage),
}

/// An artist's page: their profile, a few of their songs, and their releases.
/// The songs are the track list itself (`AppState::tracks`, with the artist as
/// its context), so "All songs" just shows that list.
pub struct ArtistPage {
    pub uri: Uri,
    pub profile: Option<ArtistProfile>,
    pub releases: Paged<Release>,
    /// Cursor over the page's selectable rows (`choices`).
    pub selected: usize,
    /// Search offset of the next page of songs to fetch; `None` when they're
    /// all in (or cached).
    pub songs_next: Option<u32>,
    /// A call for this page is in flight. The page loads one call at a time.
    pub busy: bool,
    profile_at: Option<Instant>,
    releases_at: Option<Instant>,
}

/// One row of an artist page. Headings can't be selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtistRow {
    Heading(&'static str),
    Song(usize),
    AllSongs(u32),
    Release(usize),
}

impl ArtistPage {
    /// Songs shown on the page; the rest are behind "All songs".
    pub const SONGS: usize = 10;
    const PROFILE_TTL: Duration = Duration::from_secs(30 * 60);
    const RELEASES_TTL: Duration = Duration::from_secs(24 * 60 * 60);

    pub fn new(uri: Uri) -> Self {
        Self {
            uri,
            profile: None,
            releases: Paged::default(),
            selected: 0,
            songs_next: None,
            busy: false,
            profile_at: None,
            releases_at: None,
        }
    }

    pub fn profile_stale(&self) -> bool {
        !matches!(self.profile_at, Some(at) if at.elapsed() < Self::PROFILE_TTL)
    }

    pub fn releases_stale(&self) -> bool {
        !matches!(self.releases_at, Some(at) if at.elapsed() < Self::RELEASES_TTL)
    }

    /// When the profile was fetched; the oldest page leaves the cache first.
    pub fn fetched_at(&self) -> Option<Instant> {
        self.profile_at
    }

    pub fn set_profile(&mut self, profile: ArtistProfile) {
        self.profile = Some(profile);
        self.profile_at = Some(Instant::now());
    }

    /// A first page replaces the list (a refresh); any other page must
    /// continue it, or it's stale and dropped.
    pub fn add_releases(&mut self, page: Page<Release>) {
        if page.offset == 0 {
            self.releases.items.clear();
            self.releases_at = Some(Instant::now());
        } else if page.offset as usize != self.releases.items.len() {
            return;
        }
        self.releases.absorb(page);
    }

    /// Every row, in order: songs first (no heading: they're the page's track
    /// list), then releases grouped by section. Empty sections are left out.
    pub fn rows(&self, songs: &[Track], songs_total: u32) -> Vec<ArtistRow> {
        let mut rows = Vec::new();
        if !songs.is_empty() {
            rows.extend((0..songs.len().min(Self::SONGS)).map(ArtistRow::Song));
            let total = (songs_total as usize).max(songs.len());
            if total > Self::SONGS {
                rows.push(ArtistRow::AllSongs(total as u32));
            }
        }
        for (kind, heading) in [
            (ReleaseKind::Album, "ALBUMS"),
            (ReleaseKind::Single, "SINGLES & EPS"),
            (ReleaseKind::Compilation, "COMPILATIONS"),
            (ReleaseKind::AppearsOn, "APPEARS ON"),
        ] {
            let mut group = self.releases.items.iter().enumerate().filter(|(_, r)| r.kind == kind).peekable();
            if group.peek().is_some() {
                rows.push(ArtistRow::Heading(heading));
                rows.extend(group.map(|(i, _)| ArtistRow::Release(i)));
            }
        }
        rows
    }

    /// The rows the cursor can land on; `selected` indexes this.
    pub fn choices(&self, songs: &[Track], songs_total: u32) -> Vec<ArtistRow> {
        self.rows(songs, songs_total).into_iter().filter(|r| !matches!(r, ArtistRow::Heading(_))).collect()
    }

    #[cfg(test)]
    pub fn age(&mut self, by: Duration) {
        for at in [&mut self.profile_at, &mut self.releases_at].into_iter().flatten() {
            *at -= by;
        }
    }
}

/// Values that cost extra API calls to work out, with when each was fetched.
/// A stale value still shows until the background refreshes it.
/// What an artist's library row says about their catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Catalog {
    /// Every release is listed, so albums and singles can be counted.
    Counts { albums: u32, singles: u32 },
    /// Only part is listed: the release call's total.
    Releases(u32),
}

impl Catalog {
    /// From one artist's listed releases and the call's total.
    pub fn of(releases: &[crate::app::model::Release], total: u32) -> Option<Self> {
        use crate::app::model::ReleaseKind;
        if releases.len() as u32 >= total {
            let count = |k| releases.iter().filter(|r| r.kind == k).count() as u32;
            return Some(Self::Counts { albums: count(ReleaseKind::Album), singles: count(ReleaseKind::Single) });
        }
        (total > 0).then_some(Self::Releases(total))
    }
}

pub struct Timed<V> {
    map: HashMap<Uri, (V, Instant)>,
    ttl: Duration,
}

impl<V> Timed<V> {
    pub fn new(ttl: Duration) -> Self {
        Self { map: HashMap::new(), ttl }
    }

    pub fn get(&self, uri: &str) -> Option<&V> {
        self.map.get(uri).map(|(v, _)| v)
    }

    pub fn is_fresh(&self, uri: &str) -> bool {
        self.map.get(uri).is_some_and(|(_, at)| at.elapsed() < self.ttl)
    }

    pub fn put(&mut self, uri: &str, value: V) {
        self.map.insert(uri.to_string(), (value, Instant::now()));
    }

    #[cfg(test)]
    pub fn age(&mut self, uri: &str, by: Duration) {
        if let Some((_, at)) = self.map.get_mut(uri) {
            *at -= by;
        }
    }
}

/// The one background job in flight. A job can take several calls.
#[derive(Clone, Debug, PartialEq)]
pub enum Background {
    /// Summing a playlist's track lengths, page by page.
    PlaylistLength { uri: Uri, offset: u32, sum: Duration },
}

/// A track list as it was last seen, kept so re-opening it is instant.
#[derive(Clone)]
pub struct CachedTracks {
    pub items: Vec<Track>,
    pub total: u32,
    pub selected: usize,
    pub duration: Duration,
    /// When its first page was fetched; freshness is measured from here.
    stored: Instant,
}

/// In-memory cache of opened track lists, keyed by context uri, least
/// recently used first out. How long an entry stays fresh depends on what
/// it is (`ttl`).
#[derive(Default)]
pub struct TrackCache {
    entries: HashMap<Uri, CachedTracks>,
    order: VecDeque<Uri>,
}

impl TrackCache {
    const CAP: usize = 32;

    /// Catalog albums never change. Artist tracks drift slowly. Playlists and
    /// Liked Songs can be edited in other apps, so they go stale quickly.
    fn ttl(uri: &str) -> Option<Duration> {
        if uri.starts_with("spotify:album:") {
            None
        } else if uri.starts_with("spotify:artist:") {
            Some(Duration::from_secs(30 * 60))
        } else {
            Some(Duration::from_secs(10 * 60))
        }
    }

    pub fn fresh(&mut self, uri: &str) -> Option<&CachedTracks> {
        let entry = self.entries.get(uri)?;
        if Self::ttl(uri).is_some_and(|ttl| entry.stored.elapsed() >= ttl) {
            self.remove(uri);
            return None;
        }
        self.touch(uri);
        self.entries.get(uri)
    }

    /// Store the list's current state. `fetched_now` restarts its freshness
    /// (a first page just arrived); otherwise the original fetch time is kept.
    pub fn put(&mut self, uri: &str, tracks: &Paged<Track>, duration: Duration, fetched_now: bool) {
        let stored = match self.entries.get(uri) {
            Some(old) if !fetched_now => old.stored,
            _ => Instant::now(),
        };
        let entry = CachedTracks {
            items: tracks.items.clone(),
            total: tracks.total,
            selected: tracks.selected,
            duration,
            stored,
        };
        self.entries.insert(uri.to_string(), entry);
        self.touch(uri);
        while self.order.len() > Self::CAP {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }

    /// Read without touching LRU order or freshness: for showing what's known.
    pub fn peek(&self, uri: &str) -> Option<&CachedTracks> {
        self.entries.get(uri)
    }

    pub fn remove(&mut self, uri: &str) {
        self.entries.remove(uri);
        self.order.retain(|u| u != uri);
    }

    fn touch(&mut self, uri: &str) {
        self.order.retain(|u| u != uri);
        self.order.push_back(uri.to_string());
    }

    #[cfg(test)]
    pub fn age(&mut self, uri: &str, by: Duration) {
        if let Some(e) = self.entries.get_mut(uri) {
            e.stored -= by;
        }
    }

    #[cfg(test)]
    pub fn contains(&self, uri: &str) -> bool {
        self.entries.contains_key(uri)
    }
}

/// Move a list cursor by `delta`. Wrapping past either end is allowed only once
/// the whole list is loaded (`wrap`); until then both ends are hard stops.
pub fn step(selected: usize, len: usize, delta: i32, wrap: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let target = selected as i64 + i64::from(delta);
    if wrap {
        target.rem_euclid(len as i64) as usize
    } else {
        target.clamp(0, len as i64 - 1) as usize
    }
}

pub struct AppState {
    pub focus: Pane,
    pub lib_mode: LibraryMode,
    pub overlay: Overlay,

    /// Resizable side-pane widths (columns).
    pub lib_width: u16,
    pub np_width: u16,

    pub playlists: Paged<Playlist>,
    pub artists: Paged<Artist>,
    /// Playlist lengths; `None` when too long or it couldn't be worked out.
    pub playlist_lengths: Timed<Option<Duration>>,
    /// Artists' (albums, singles) counts; `None` when counting failed.
    pub discographies: Timed<Catalog>,
    pub background: Option<Background>,
    pub albums: Paged<Album>,

    /// What the main panel shows: the track list or an artist page.
    pub view: View,
    /// Artist pages to go back to with Esc, most recent last.
    pub back: Vec<Uri>,
    /// Artist pages seen this session, so revisiting one is instant.
    pub artist_pages: HashMap<Uri, ArtistPage>,

    pub active_context: Option<Uri>,
    /// The query whose results are the `spotui:search` track list.
    pub search_query: Option<String>,
    /// When the search box's query goes out: pushed back by every edit and sent
    /// by `Tick` once typing pauses, so a query costs one call, not one per key.
    pub search_due: Option<Instant>,
    pub tracks: Paged<Track>,
    /// Running sum of loaded track durations. Grows as pages arrive.
    pub tracks_duration: std::time::Duration,
    pub track_cache: TrackCache,
    /// What plays next: the list playback was started from, kept apart from
    /// the list on screen so browsing never changes it.
    pub playing_context: Option<Uri>,
    /// The playing list's name, saved when playback starts, so it's right
    /// even after browsing away (search results, an album from search).
    pub playing_name: Option<String>,
    pub play_queue: Paged<Track>,
    /// Tracks that failed to load in a row. Playback stops at a limit instead
    /// of running through the whole list (e.g. while offline).
    pub failed_in_row: u8,
    pub connection: Connection,
    /// Play once the stream is back: it was playing when it dropped, or a
    /// track was started meanwhile.
    pub resume_on_reconnect: bool,

    /// Decoded album art keyed by URL. `cover_order` tracks insertion for LRU eviction.
    pub cover_cache: HashMap<Uri, Cover>,
    pub cover_order: VecDeque<Uri>,
    pub queue: Vec<Track>,

    /// When true, the next successful LoadedTracks should immediately advance
    /// to the first newly loaded track (used when Next/EndOfTrack hits the
    /// page boundary).
    pub pending_advance: bool,

    /// Shuffled play order of the play queue (indices).
    /// Empty when shuffle is off. Regenerated on toggle and when more tracks arrive.
    pub shuffle_order: Vec<usize>,
    pub shuffle_cursor: usize,

    pub playback: Playback,
    pub last_sync: Instant,

    pub last_error: Option<String>,
    /// When `last_error` was set; it's hidden after `ERROR_TTL`.
    pub error_at: Instant,
    pub should_quit: bool,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            focus: Pane::Tracks,
            lib_mode: LibraryMode::Playlists,
            overlay: Overlay::None,
            lib_width: 26,
            np_width: 36,
            playlists: Paged::default(),
            artists: Paged::default(),
            // Playlists can be edited elsewhere; release counts rarely change.
            // Long: opening a playlist refreshes it for free, so this only
            // keeps the background lane from re-polling every row.
            playlist_lengths: Timed::new(Duration::from_secs(24 * 60 * 60)),
            discographies: Timed::new(Duration::from_secs(24 * 60 * 60)),
            background: None,
            albums: Paged::default(),
            view: View::Tracks,
            back: Vec::new(),
            artist_pages: HashMap::new(),
            active_context: None,
            search_query: None,
            search_due: None,
            tracks: Paged::default(),
            tracks_duration: std::time::Duration::ZERO,
            track_cache: TrackCache::default(),
            playing_context: None,
            play_queue: Paged::default(),
            failed_in_row: 0,
            playing_name: None,
            connection: Connection::Online,
            resume_on_reconnect: false,
            cover_cache: HashMap::new(),
            cover_order: VecDeque::new(),
            queue: Vec::new(),
            pending_advance: false,
            shuffle_order: Vec::new(),
            shuffle_cursor: 0,
            playback: Playback { volume: 100, ..Default::default() },
            last_sync: Instant::now(),
            last_error: None,
            error_at: Instant::now(),
            should_quit: false,
        }
    }

    /// What an opened list told us: its song count, and its length once every
    /// song is loaded. From the list on screen or the track cache: 0 calls.
    pub fn opened_list_info(&self, uri: &str) -> Option<(u32, Option<Duration>)> {
        let on_screen = matches!(self.view, View::Tracks) && self.active_context.as_deref() == Some(uri);
        let (total, loaded, length) = if on_screen {
            (self.tracks.total, self.tracks.items.len(), self.tracks_duration)
        } else {
            let c = self.track_cache.peek(uri)?;
            (c.total, c.items.len(), c.duration)
        };
        let complete = total > 0 && loaded as u32 >= total;
        Some((total, complete.then_some(length)))
    }

    /// A list's name for display, from whatever is loaded: Liked Songs, the
    /// search, a playlist, album or artist. An album opened from search
    /// falls back to its tracks' album name while it's on screen.
    pub fn context_name(&self, uri: &str) -> Option<String> {
        if uri == super::model::LIKED_URI {
            return Some("Liked Songs".into());
        }
        if uri == "spotui:search" {
            return Some(match &self.search_query {
                Some(q) => format!("search “{q}”"),
                None => "search".into(),
            });
        }
        let named = |name: &str| Some(name.to_string());
        if let Some(p) = self.playlists.items.iter().find(|p| p.uri == uri) {
            return named(&p.name);
        }
        if let Some(a) = self.albums.items.iter().find(|a| a.uri == uri) {
            return named(&a.name);
        }
        if let Some(a) = self.artists.items.iter().find(|a| a.uri == uri) {
            return named(&a.name);
        }
        let shown = match &self.view {
            View::Artist(p) => Some(p),
            View::Tracks => None,
        };
        for page in self.artist_pages.values().chain(shown) {
            if page.uri == uri {
                return page.profile.as_ref().map(|p| p.name.clone());
            }
            if let Some(r) = page.releases.items.iter().find(|r| r.uri == uri) {
                return named(&r.name);
            }
        }
        if uri.starts_with("spotify:album:") && self.active_context.as_deref() == Some(uri) {
            return self.tracks.items.first().map(|t| t.album.clone()).filter(|a| !a.is_empty());
        }
        None
    }

    /// Progress to show = last known progress + time since the last push,
    /// clamped to track length. Keeps the bar moving between playback events
    /// without the reducer doing clock math.
    pub fn display_progress(&self) -> Duration {
        if !self.playback.is_playing {
            return self.playback.progress;
        }
        let p = self.playback.progress + self.last_sync.elapsed();
        match &self.playback.track {
            Some(t) => p.min(t.duration),
            None => p,
        }
    }
}
