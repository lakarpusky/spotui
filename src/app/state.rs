//! The single application state. Owned by the event loop; nothing mutates it
//! except the reducer. The UI borrows it immutably to draw.

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;

use lru::LruCache;
use std::time::{Duration, Instant};

use super::action::Edit;
use super::filter::Sort;
use super::filter::{shows, ReleaseFilter};
use super::model::{
    Album, Artist, Connection, Cover, Loadable, Playback, Playlist, Release, ReleaseKind, SearchCategory,
    SearchResults, Track, Uri, LIKED_URI,
};
use super::ports::Page;
use super::session::Pending;
use super::settings::{fit_width, CoverEra, Settings, SettingsPage, ViewMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Library,
    Tracks,
}

/// What the player holds. An ended or failed song can't be resumed, only loaded again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Deck {
    #[default]
    Empty,
    /// Asked for, no sound yet.
    Loading,
    Loaded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LibraryMode {
    #[default]
    Playlists,
    Artists,
    Albums,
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

impl LibraryMode {
    const ORDER: [Self; 3] = [Self::Playlists, Self::Artists, Self::Albums];

    /// The list `dir` steps away, wrapping: what `[` and `]` switch to.
    pub fn step(self, dir: i32) -> Self {
        let i = Self::ORDER.iter().position(|m| *m == self).unwrap_or(0) as i32;
        Self::ORDER[(i + dir).rem_euclid(Self::ORDER.len() as i32) as usize]
    }

    pub fn index(self) -> usize {
        Self::ORDER.iter().position(|m| *m == self).unwrap_or(0)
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
            Self::Tracks => Self::Library,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Overlay {
    None,
    Search {
        query: String,
        category: SearchCategory,
        results: Loadable<SearchResults>,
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
    /// Without the `skipped` rows.
    pub total: u32,
    /// Rows Spotify counts so far that aren't in `items` (`Page::skipped`), less
    /// those only here: the play queue keeps a song removed since.
    pub skipped: i32,
    pub loading: bool,
    /// Its first page couldn't be read: empty, but not known to be.
    pub failed: bool,
    /// The offset of a page on its way when the list was edited: it may be from
    /// before or after, so it's read again.
    pub outdated: Option<u32>,
    /// `:sort`, on a track list: see `Paged::matching`.
    pub sort: Option<Sort>,
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            selected: 0,
            total: 0,
            skipped: 0,
            loading: false,
            failed: false,
            outdated: None,
            sort: None,
        }
    }
}

impl<T> Paged<T> {
    pub fn absorb(&mut self, page: Page<T>) {
        self.items.extend(page.items);
        self.skipped += page.skipped as i32;
        self.total = page.total.saturating_add_signed(-self.skipped);
        self.loading = false;
        self.failed = false;
        self.outdated = None;
    }

    /// Call it before the edit moves where the next page starts.
    pub fn about_to_change(&mut self) {
        if self.loading {
            self.outdated.get_or_insert(self.next_offset());
        }
    }

    pub fn load_failed(&mut self) {
        self.loading = false;
        self.failed = self.items.is_empty();
        self.outdated = None;
    }

    /// Where the next page starts, as Spotify counts.
    pub fn next_offset(&self) -> u32 {
        (self.items.len() as u32).saturating_add_signed(self.skipped)
    }

    pub fn has_more(&self) -> bool {
        (self.items.len() as u32) < self.total
    }

    pub fn near_end(&self, margin: usize) -> bool {
        self.selected + margin >= self.items.len()
    }

    pub fn move_by(&mut self, delta: i32) {
        self.selected = step(self.selected, self.items.len(), delta, !self.has_more());
    }

    pub fn wants_more(&self, margin: usize) -> bool {
        self.has_more() && !self.loading && self.near_end(margin)
    }
}

#[derive(Default)]
#[expect(clippy::large_enum_variant, reason = "only one exists at a time")]
pub enum View {
    #[default]
    Tracks,
    Artist(ArtistPage),
    Settings(SettingsPage),
}

pub struct ArtistPage {
    pub uri: Uri,
    /// From the row it was opened from (library or search): no call.
    pub name: String,
    pub releases: Paged<Release>,
    /// Index into `choices()`.
    pub selected: usize,
    releases_at: Option<Instant>,
    pub filter: ReleaseFilter,
    /// Name filter (`:/text`), on top of `filter`.
    pub name_filter: String,
    /// `:sort`, over what the filters keep.
    pub sort: Option<Sort>,
    /// Each filter group's own list, and when its first page came.
    groups: HashMap<ReleaseKind, (Paged<Release>, Option<Instant>)>,
    /// Seeded groups still waiting for Spotify's own total.
    seeded: HashSet<ReleaseKind>,
}

/// Page 0 replaces the list; any other page must continue it or is dropped.
fn add_page(list: &mut Paged<Release>, at: &mut Option<Instant>, page: Page<Release>) {
    if page.offset == 0 {
        list.items.clear();
        *at = Some(Instant::now());
    } else if page.offset as usize != list.items.len() {
        list.loading = false;
        return;
    }
    list.absorb(page);
}

impl ArtistPage {
    const RELEASES_TTL: Duration = Duration::from_secs(24 * 60 * 60);

    pub fn new(uri: Uri, name: String) -> Self {
        Self {
            uri,
            name,
            releases: Paged::default(),
            selected: 0,
            releases_at: None,
            filter: ReleaseFilter::All,
            name_filter: String::new(),
            sort: None,
            groups: HashMap::new(),
            seeded: HashSet::new(),
        }
    }

    /// Where the filter reads (`None`: the all-releases list). What's here comes
    /// first; its group is fetched only when nothing of its kind is loaded.
    pub fn source(&self) -> Option<ReleaseKind> {
        let kind = self.filter.group()?;
        let read = self.releases_at.is_some();
        let rank = |k: ReleaseKind| ReleaseKind::ORDER.iter().position(|o| *o == k);
        let kind_all_in = self.releases.items.iter().any(|r| rank(r.kind) > rank(kind));
        if read && (!self.releases.has_more() || kind_all_in) {
            return None;
        }
        if self.groups.get(&kind).is_some_and(|(list, at)| at.is_some() || list.loading) {
            return Some(kind);
        }
        if read && self.releases.items.iter().any(|r| self.filter.keeps(r)) {
            return None;
        }
        Some(kind)
    }

    pub fn shown_read(&self) -> bool {
        match self.source() {
            None => self.releases_at.is_some(),
            Some(kind) => self.groups.get(&kind).is_some_and(|(_, at)| at.is_some()),
        }
    }

    /// Missing, or past its TTL.
    pub fn releases_stale(&self) -> bool {
        let at = match self.source() {
            None => self.releases_at,
            Some(kind) => self.groups.get(&kind).and_then(|(_, at)| *at),
        };
        !matches!(at, Some(at) if at.elapsed() < Self::RELEASES_TTL)
    }

    /// `None` for a group not fetched yet.
    pub fn shown(&self) -> Option<&Paged<Release>> {
        match self.source() {
            None => Some(&self.releases),
            Some(kind) => self.groups.get(&kind).map(|(list, _)| list),
        }
    }

    pub fn shown_mut(&mut self) -> &mut Paged<Release> {
        match self.source() {
            None => &mut self.releases,
            Some(kind) => &mut self.groups.entry(kind).or_insert_with(|| (Paged::default(), None)).0,
        }
    }

    /// Nothing more of the filter's kind to fetch. Spotify lists the groups in
    /// order (albums, singles, compilations), so in the all-releases list a kind
    /// is complete once a later one shows up.
    pub fn fully_loaded(&self) -> bool {
        let Some(list) = self.shown() else { return false };
        if !list.has_more() {
            return true;
        }
        match (self.source(), self.filter.group()) {
            (None, Some(kind)) => {
                let rank = |k: ReleaseKind| ReleaseKind::ORDER.iter().position(|o| *o == k);
                list.items.iter().any(|r| rank(r.kind) > rank(kind))
            }
            _ => false,
        }
    }

    /// Start the filter's group from its releases already loaded, to fetch on and
    /// get its exact total. Until then the all-releases total stands in, so a
    /// failed call doesn't look complete.
    pub fn seed_group(&mut self, kind: ReleaseKind) {
        let items: Vec<Release> = self.releases.items.iter().filter(|r| r.kind == kind).cloned().collect();
        let list = Paged { items, total: self.releases.total, ..Default::default() };
        self.groups.insert(kind, (list, self.releases_at));
        self.seeded.insert(kind);
    }

    /// `total` is Spotify's own, not the seed's stand-in.
    pub fn total_known(&self) -> bool {
        self.source().is_none_or(|kind| !self.seeded.contains(&kind))
    }

    pub fn stop_loading(&mut self, group: Option<ReleaseKind>) {
        let list = match group {
            None => Some(&mut self.releases),
            Some(kind) => self.groups.get_mut(&kind).map(|(list, _)| list),
        };
        if let Some(list) = list {
            list.loading = false;
        }
    }

    /// When its releases were fetched; the oldest page leaves the cache first.
    pub fn fetched_at(&self) -> Option<Instant> {
        self.releases_at
    }

    pub fn add_releases(&mut self, group: Option<ReleaseKind>, page: Page<Release>) {
        match group {
            None => add_page(&mut self.releases, &mut self.releases_at, page),
            Some(kind) => {
                let (list, at) = self.groups.entry(kind).or_insert_with(|| (Paged::default(), None));
                let continues = page.offset == 0 || page.offset as usize == list.items.len();
                add_page(list, at, page);
                if continues {
                    self.seeded.remove(&kind);
                }
            }
        }
        self.sync_groups();
    }

    /// Whichever list has read further fills in the other (same order), so a
    /// filter switch never refetches. Only between fresh lists, one a prefix of the other.
    fn sync_groups(&mut self) {
        let fresh = |at: Option<Instant>| at.is_some_and(|t| t.elapsed() < Self::RELEASES_TTL);
        if !fresh(self.releases_at) {
            return;
        }
        for (kind, (group, at)) in self.groups.iter_mut() {
            if !fresh(*at) {
                continue;
            }
            let mine: Vec<Release> = self.releases.items.iter().filter(|r| r.kind == *kind).cloned().collect();
            let n = mine.len().min(group.items.len());
            if mine[..n].iter().zip(&group.items[..n]).any(|(a, b)| a.uri != b.uri) {
                continue;
            }
            if group.items.len() > mine.len() {
                // Only if the all-releases list ends inside this kind.
                if self.releases.items.last().is_some_and(|r| r.kind == *kind) {
                    self.releases.items.extend(group.items[mine.len()..].iter().cloned());
                }
            } else {
                group.items.extend(mine.into_iter().skip(n));
            }
        }
    }

    /// A release on this page, from any list read.
    pub fn release(&self, uri: &str) -> Option<&Release> {
        let groups = self.groups.values().flat_map(|(list, _)| &list.items);
        self.releases.items.iter().chain(groups).find(|r| r.uri == uri)
    }

    pub fn select(&mut self, uri: &str) {
        let Some(list) = self.shown() else { return };
        let at = self.choices().iter().position(|&i| list.items[i].uri == uri);
        if let Some(i) = at {
            self.selected = i;
        }
    }

    /// Indexes into `shown()` in display order: albums, singles & EPs,
    /// compilations; filtered, only what the filter keeps. Sorted, once all of
    /// that is here.
    pub fn choices(&self) -> Vec<usize> {
        let Some(list) = self.shown() else { return vec![] };
        let keeps = |r: &Release| self.filter.keeps(r) && shows(r, &self.name_filter);
        let mut idx: Vec<usize> = (0..list.items.len()).filter(|&i| keeps(&list.items[i])).collect();
        if self.filter == ReleaseFilter::All {
            let rank = |k: ReleaseKind| ReleaseKind::ORDER.iter().position(|o| *o == k);
            idx.sort_by_key(|&i| rank(list.items[i].kind));
        }
        if let Some(sort) = self.sort.filter(|_| self.fully_loaded()) {
            idx.sort_by(|&a, &b| sort.order(&list.items[a], &list.items[b]));
        }
        idx
    }

    /// Move by card rows in a `cols`-wide grid, keeping the column; wraps when `wrap`.
    pub fn move_rows(&mut self, rows: i32, cols: usize, wrap: bool) {
        let n = self.choices().len();
        if n == 0 {
            return;
        }
        let cols = cols.max(1);
        let mut i = self.selected.min(n - 1);
        for _ in 0..rows.unsigned_abs() {
            let col = i % cols;
            i = if rows > 0 {
                if i / cols + 1 < n.div_ceil(cols) {
                    (i + cols).min(n - 1)
                } else if wrap {
                    col
                } else {
                    break;
                }
            } else if i >= cols {
                i - cols
            } else if wrap {
                ((n - 1) / cols * cols + col).min(n - 1)
            } else {
                break;
            };
        }
        self.selected = i;
    }

    #[cfg(test)]
    pub fn age(&mut self, by: Duration) {
        if let Some(at) = &mut self.releases_at {
            *at -= by;
        }
    }
}

/// Covers kept in memory (each ~12 KB), least recently used out first.
const COVER_CACHE_CAP: NonZeroUsize = NonZeroUsize::MIN.saturating_add(511);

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

    pub fn remove(&mut self, uri: &str) {
        self.map.remove(uri);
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
    PlaylistLength { uri: Uri, offset: u32, sum: Duration },
}

/// A track list as it was last seen, kept so re-opening it is instant.
#[derive(Clone)]
pub struct CachedTracks {
    pub items: Vec<Track>,
    pub total: u32,
    pub skipped: i32,
    pub selected: usize,
    pub duration: Duration,
    /// For Esc and `g`; opening the list anew drops it.
    pub sort: Option<Sort>,
    /// When its first page was fetched; freshness is measured from here.
    stored: Instant,
    /// Changed in another app since: `g` and Esc still show it, opening it reads it again.
    outdated: bool,
}

impl CachedTracks {
    pub fn next_offset(&self) -> u32 {
        (self.items.len() as u32).saturating_add_signed(self.skipped)
    }
}

impl From<CachedTracks> for Paged<Track> {
    fn from(c: CachedTracks) -> Self {
        Self {
            items: c.items,
            total: c.total,
            skipped: c.skipped,
            selected: c.selected,
            sort: c.sort,
            ..Default::default()
        }
    }
}

impl Paged<Track> {
    /// The same songs as a list of their own, cursor on the first.
    pub fn songs(&self) -> Self {
        self.songs_at(0)
    }

    pub fn songs_at(&self, selected: usize) -> Self {
        Self {
            items: self.items.clone(),
            total: self.total,
            skipped: self.skipped,
            selected,
            sort: self.sort,
            ..Default::default()
        }
    }
}

/// In-memory cache of opened track lists, keyed by context uri, least
/// recently used first out. How long an entry stays fresh depends on what
/// it is (`ttl`).
pub struct TrackCache {
    entries: LruCache<Uri, CachedTracks>,
}

impl Default for TrackCache {
    fn default() -> Self {
        Self { entries: LruCache::new(NonZeroUsize::MIN.saturating_add(31)) }
    }
}

impl TrackCache {
    /// Catalog albums never change. Playlists and Liked Songs can be edited
    /// in other apps, so they go stale quickly.
    fn ttl(uri: &str) -> Option<Duration> {
        if uri.starts_with("spotify:album:") {
            None
        } else {
            Some(Duration::from_secs(10 * 60))
        }
    }

    pub fn fresh(&mut self, uri: &str) -> Option<&CachedTracks> {
        let entry = self.entries.peek(uri)?;
        if entry.outdated || Self::ttl(uri).is_some_and(|ttl| entry.stored.elapsed() >= ttl) {
            self.remove(uri);
            return None;
        }
        self.entries.get(uri)
    }

    /// Store the list's current state. `fetched_now` restarts its freshness
    /// (a first page just arrived); otherwise the original fetch time is kept.
    pub fn put(&mut self, uri: &str, tracks: &Paged<Track>, duration: Duration, fetched_now: bool) {
        let (stored, outdated) = match self.entries.peek(uri) {
            Some(old) if !fetched_now => (old.stored, old.outdated),
            _ => (Instant::now(), false),
        };
        let entry = CachedTracks {
            items: tracks.items.clone(),
            total: tracks.total,
            skipped: tracks.skipped,
            selected: tracks.selected,
            duration,
            sort: tracks.sort,
            stored,
            outdated,
        };
        self.entries.put(uri.to_string(), entry);
    }

    pub fn is_outdated(&self, uri: &str) -> bool {
        self.entries.peek(uri).is_some_and(|e| e.outdated)
    }

    pub fn outdate(&mut self, uri: &str) {
        if let Some(entry) = self.entries.peek_mut(uri) {
            entry.outdated = true;
        }
    }

    /// Read without touching LRU order or freshness: for showing what's known.
    pub fn peek(&self, uri: &str) -> Option<&CachedTracks> {
        self.entries.peek(uri)
    }

    pub fn remove(&mut self, uri: &str) {
        self.entries.pop(uri);
    }

    #[cfg(test)]
    pub fn age(&mut self, uri: &str, by: Duration) {
        if let Some(e) = self.entries.peek_mut(uri) {
            e.stored -= by;
        }
    }

    #[cfg(test)]
    pub fn contains(&self, uri: &str) -> bool {
        self.entries.contains(uri)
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

impl AppState {
    pub fn lib_filter(&self) -> &str {
        &self.lib_filters[self.lib_mode.index()]
    }
}

#[derive(Debug, Default)]
pub struct Recheck {
    /// The library was edited here meanwhile, so the answer may be from before.
    pub edited: bool,
}

/// A list that changed in another app, read again page by page.
pub struct Update {
    pub uri: Uri,
    pub new: Paged<Track>,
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
        self.new = Paged { loading, outdated: loading.then_some(0), ..Default::default() };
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
    pub focus: Pane,
    pub lib_mode: LibraryMode,
    pub overlay: Overlay,
    /// The floating key panel (`?`). Not modal: every key still works.
    pub keys_open: bool,

    /// The library pane's width (columns), resizable.
    pub lib_width: u16,
    /// The most this window shows of it (`Action::Layout`).
    pub lib_max: u16,
    /// Too narrow for both panes: the focused one shows.
    pub one_pane: bool,
    pub track_view: ViewMode,
    pub artist_view: ViewMode,
    pub cover_era: CoverEra,
    /// The track list's columns that can be hidden (`:col`).
    pub album_column: bool,
    pub time_column: bool,
    /// Cards per row as last drawn (`Action::ArtistColumns`).
    pub artist_cols: u16,

    pub playlists: Paged<Playlist>,
    /// `:refresh` is asking what changed in other apps.
    pub recheck: Option<Recheck>,
    /// Read again in the background, the first one now.
    pub updates: VecDeque<Update>,
    pub artists: Paged<Artist>,
    /// Each library list's name filter (`:/text`), by `LibraryMode::index`.
    pub lib_filters: [String; 3],
    /// Playlist lengths; `None` when too long or it couldn't be worked out.
    pub playlist_lengths: Timed<Option<Duration>>,
    /// Artists' release counts (albums + singles), from their first release page.
    pub release_totals: Timed<u32>,
    pub background: Option<Background>,
    pub albums: Paged<Album>,

    pub view: View,
    /// What Esc goes back to, most recent last: the artist page an album was
    /// opened from, or the list `:go` left.
    pub back: Vec<Uri>,
    /// `:go:album`: the album opening, and the song to put the cursor on.
    pub go_to_song: Option<(Uri, Uri)>,
    /// Artist pages seen this session, so revisiting one is instant.
    pub artist_pages: HashMap<Uri, ArtistPage>,

    pub active_context: Option<Uri>,
    /// The query whose results are the `spotui:search` track list.
    pub search_query: Option<String>,
    /// When the search box's query goes out: pushed back by every edit and sent
    /// by `Tick` once typing pauses, so a query costs one call, not one per key.
    pub search_due: Option<Instant>,
    /// When the resting cursor's next page is asked for, and for which list
    /// (`rest_then_page`).
    pub page_due: Option<(Instant, u8)>,
    pub tracks: Paged<Track>,
    /// Name filter (`:/text`) on the track list shown; cleared when another opens.
    pub tracks_filter: String,
    pub tracks_duration: std::time::Duration,
    pub track_cache: TrackCache,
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

    /// Decoded album art keyed by URL.
    pub cover_cache: LruCache<Uri, Cover>,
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
    pub typing: Typing,
    /// The playlist `:remove` waits on Enter to remove, and its prompt. The
    /// command line stays open meanwhile; editing or closing it calls it off.
    pub confirm: Option<(Uri, String)>,
    /// A change waiting for Spotify to say whether it's in the library: an
    /// album to remove, a song to like.
    pub pending_check: Option<Edit>,
    /// Albums saved, artists followed and songs liked (true) or not (false), as checked or
    /// edited this session; the loaded lists answer the rest.
    pub saved: HashMap<Uri, bool>,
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
            focus: Pane::Tracks,
            lib_mode: LibraryMode::Playlists,
            overlay: Overlay::None,
            keys_open: false,
            lib_filters: Default::default(),
            lib_width: 26,
            lib_max: fit_width(i32::MAX),
            one_pane: false,
            track_view: ViewMode::List,
            artist_view: ViewMode::Grid,
            cover_era: CoverEra::default(),
            album_column: true,
            time_column: true,
            artist_cols: 1,
            playlists: Paged::default(),
            recheck: None,
            updates: VecDeque::new(),
            artists: Paged::default(),
            // Playlists can be edited elsewhere; release counts rarely change.
            // Long: opening a playlist refreshes it for free, so this only
            // keeps the background lane from re-polling every row.
            playlist_lengths: Timed::new(Duration::from_secs(24 * 60 * 60)),
            release_totals: Timed::new(Duration::from_secs(24 * 60 * 60)),
            background: None,
            albums: Paged::default(),
            view: View::Tracks,
            back: Vec::new(),
            go_to_song: None,
            artist_pages: HashMap::new(),
            active_context: None,
            search_query: None,
            search_due: None,
            page_due: None,
            tracks: Paged::default(),
            tracks_filter: String::new(),
            tracks_duration: std::time::Duration::ZERO,
            track_cache: TrackCache::default(),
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
            cover_cache: LruCache::new(COVER_CACHE_CAP),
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
            typing: Typing::default(),
            confirm: None,
            pending_check: None,
            saved: HashMap::new(),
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

    /// What an opened list told us: its song count, and its length once every
    /// song is loaded. From the list on screen or the track cache: 0 calls.
    pub fn opened_list_info(&self, uri: &str) -> Option<(u32, Option<Duration>)> {
        let on_screen = self.active_context.as_deref() == Some(uri);
        let (total, loaded, length) = if on_screen {
            (self.tracks.total, self.tracks.items.len(), self.tracks_duration)
        } else {
            let c = self.track_cache.peek(uri)?;
            (c.total, c.items.len(), c.duration)
        };
        let complete = total > 0 && loaded as u32 >= total;
        Some((total, complete.then_some(length)))
    }

    /// An album saved or an artist followed, as far as anything here says.
    pub fn in_library(&self, uri: &str) -> bool {
        self.library_says(uri) == Some(true)
    }

    /// The same, `None` when nothing here can tell: not checked this session,
    /// and its list isn't fully loaded.
    pub fn library_says(&self, uri: &str) -> Option<bool> {
        if let Some(saved) = self.saved.get(uri) {
            return Some(*saved);
        }
        // For a song, no library list answers: `reducer::liked_says` reads Liked Songs.
        if uri.starts_with("spotify:track:") {
            return None;
        }
        let (listed, complete) = if uri.starts_with("spotify:artist:") {
            let l = &self.artists;
            (l.items.iter().any(|a| a.uri == uri), !l.items.is_empty() && !l.has_more())
        } else {
            let l = &self.albums;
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
            View::Tracks | View::Settings(_) => None,
        };
        for page in self.artist_pages.values().chain(shown) {
            if page.uri == uri {
                return Some(page.name.clone()).filter(|n| !n.is_empty());
            }
            if let Some(r) = page.release(uri) {
                return named(&r.name);
            }
        }
        if uri.starts_with("spotify:album:") && self.active_context.as_deref() == Some(uri) {
            return self.tracks.items.first().map(|t| t.album.clone()).filter(|a| !a.is_empty());
        }
        None
    }

    /// The library pane's width on screen. A small window shows less than was
    /// chosen, without forgetting it.
    pub fn library_width(&self) -> u16 {
        self.lib_width.min(self.lib_max)
    }

    /// Wider or narrower than what's shown. Pushing past what the window
    /// allows changes nothing.
    pub fn resize_library(&mut self, by: i32) {
        let shown = self.library_width();
        let next = fit_width(i32::from(shown) + by).min(self.lib_max);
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
