//! The single application state. Owned by the event loop; nothing mutates it
//! except the reducer. The UI borrows it immutably to draw.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::model::{Album, Artist, Cover, Loadable, Playback, Playlist, SearchCategory, Track, Uri};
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

/// Values that cost extra API calls to work out, with when each was fetched.
/// A stale value still shows until the background refreshes it.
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
    pub discographies: Timed<Option<(u32, u32)>>,
    pub background: Option<Background>,
    pub albums: Paged<Album>,

    pub active_context: Option<Uri>,
    pub tracks: Paged<Track>,
    /// Running sum of loaded track durations. Grows as pages arrive.
    pub tracks_duration: std::time::Duration,
    pub track_cache: TrackCache,
    /// What plays next: the list playback was started from, kept apart from
    /// the list on screen so browsing never changes it.
    pub playing_context: Option<Uri>,
    pub play_queue: Paged<Track>,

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
            active_context: None,
            tracks: Paged::default(),
            tracks_duration: std::time::Duration::ZERO,
            track_cache: TrackCache::default(),
            playing_context: None,
            play_queue: Paged::default(),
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
