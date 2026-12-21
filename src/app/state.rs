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
    /// A discography count is in flight (they run one at a time).
    pub discography_busy: bool,
    pub albums: Paged<Album>,

    pub active_context: Option<Uri>,
    pub tracks: Paged<Track>,
    /// Running sum of loaded track durations. Grows as pages arrive.
    pub tracks_duration: std::time::Duration,

    /// Decoded album art keyed by URL. `cover_order` tracks insertion for LRU eviction.
    pub cover_cache: HashMap<Uri, Cover>,
    pub cover_order: VecDeque<Uri>,
    pub queue: Vec<Track>,

    /// When true, the next successful LoadedTracks should immediately advance
    /// to the first newly loaded track (used when Next/EndOfTrack hits the
    /// page boundary).
    pub pending_advance: bool,

    /// Shuffled play order of the currently loaded tracks (indices).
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
            discography_busy: false,
            albums: Paged::default(),
            active_context: None,
            tracks: Paged::default(),
            tracks_duration: std::time::Duration::ZERO,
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
