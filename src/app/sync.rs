//! The only code that asks for data. It sees its own state and the store; what
//! it needs from elsewhere it's handed.

use crate::app::filter::ReleaseFilter;
use crate::app::model::{LibraryMode, Loadable, ReleaseKind, SearchCategory, Track, Uri};
use crate::app::ports::{LengthPage, LENGTH_MAX_TRACKS};
use crate::app::store::{Listing, Paged, Rows, Store};
use crate::app::Effect;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub(in crate::app) const LOAD_MARGIN: usize = 10;

/// Releases come 10 per call, so page in closer to the end.
pub(in crate::app) const RELEASE_MARGIN: usize = 3;

/// Rest before the next page is asked for (`page_due`).
pub(in crate::app) const PAGE_IDLE: Duration = Duration::from_millis(300);

/// Cards, nearest the cursor, whose covers an artist page loads. Under the cap,
/// or they would push each other out and load for ever.
pub(in crate::app) const COVER_WANTED: usize = 500;

pub(in crate::app) const COVER_BATCH: usize = 3;

/// Rest between batches that downloaded something.
pub(in crate::app) const COVER_PAUSE: Duration = Duration::from_millis(250);

/// Rows either side of the cursor that background work looks at: about a
/// screenful, never the whole list.
pub(in crate::app) const BACKGROUND_WINDOW: usize = 25;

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

/// What's asked for and not answered yet, or waiting for its moment.
#[derive(Default)]
pub struct Sync {
    /// Track pages asked for and not answered yet: (list, offset).
    pub fetching: HashSet<(Uri, u32)>,
    /// Albums whose saved check is on its way.
    pub checking: HashSet<Uri>,
    pub background: Option<Background>,
    /// Read again in the background, the first one now.
    pub updates: VecDeque<Update>,
    /// `:refresh` is asking what changed in other apps.
    pub recheck: Option<Recheck>,
    /// Songs changed elsewhere, waiting for Liked Songs to be read.
    pub liked_pushed: Vec<Uri>,
    pub liked_reading: Option<LikedReading>,
    /// When `:refresh` last went out: it's allowed every 30 s.
    pub refreshed_at: Option<Instant>,
    /// When the search box's query goes out: pushed back by every edit and sent
    /// by `Tick` once typing pauses, so a query costs one call, not one per key.
    pub search_due: Option<Instant>,
    /// When the resting cursor's next page is asked for, and for which list
    /// (`rest_then_page`).
    pub page_due: Option<(Instant, u8)>,
    /// Covers on their way (false) or that failed (true): neither is asked for
    /// again. Failures are forgotten when an artist page opens or a song starts.
    pub cover_asks: HashMap<Uri, bool>,
    /// The artist page's covers being fetched now; the next few wait for them.
    pub cover_batch: HashSet<Uri>,
    /// No new batch before this, after one that downloaded something.
    pub cover_due: Option<Instant>,
}

impl Sync {
    pub fn updating(&self, uri: &str) -> bool {
        self.updates.iter().any(|u| u.uri == uri)
    }

    /// Covers that failed are tried again from here on.
    pub fn forget_failed_covers(&mut self) {
        self.cover_asks.retain(|_, failed| !*failed);
    }

    /// No batch is on its way, and none had to rest.
    pub fn covers_idle(&self) -> bool {
        self.cover_batch.is_empty() && self.cover_due.is_none_or(|due| Instant::now() >= due)
    }

    pub fn background_free(&self) -> bool {
        self.background.is_none() && self.updates.is_empty()
    }

    pub fn search_is_due(&self) -> bool {
        self.search_due.is_some_and(|due| Instant::now() >= due)
    }

    /// Each move pushes `page_due` out; `Tick` asks for the page once it
    /// passes, so fast scrolling costs nothing until it slows.
    pub fn rest_then_page(&mut self, before: (u8, usize), now: (u8, usize)) {
        // A key at the end asks for more too. Pages never load on their own.
        if now != before || self.page_due.is_none_or(|(_, list)| list != now.0) {
            self.page_due = Some((Instant::now() + PAGE_IDLE, now.0));
        }
    }
}

/// A library list, the first time it's shown and again if that failed. One
/// already on its way is never asked twice.
pub(in crate::app) fn library(store: &mut Store, mode: LibraryMode) -> Vec<Effect> {
    let (held, loading) = match mode {
        LibraryMode::Playlists => (!store.playlists.items.is_empty(), store.playlists.loading),
        LibraryMode::Artists => (!store.artists.items.is_empty(), store.artists.loading),
        LibraryMode::Albums => (!store.albums.items.is_empty(), store.albums.loading),
    };
    if held || loading {
        return vec![];
    }
    match mode {
        LibraryMode::Playlists => next_playlists(store),
        LibraryMode::Artists => next_artists(store),
        LibraryMode::Albums => next_albums(store),
    }
}

pub(in crate::app) fn next_playlists(store: &mut Store) -> Vec<Effect> {
    let list = &mut store.playlists;
    list.loading = true;
    vec![Effect::FetchPlaylists { offset: list.items.len() as u32 }]
}

/// Followed artists page by the last one's id.
pub(in crate::app) fn next_artists(store: &mut Store) -> Vec<Effect> {
    let list = &mut store.artists;
    list.loading = true;
    vec![Effect::FetchArtists { after: list.items.last().map(|a| a.uri.clone()) }]
}

pub(in crate::app) fn next_albums(store: &mut Store) -> Vec<Effect> {
    let list = &mut store.albums;
    list.loading = true;
    vec![Effect::FetchAlbums { offset: list.items.len() as u32 }]
}

/// The page on its way was asked for before an edit moved where it starts.
pub(in crate::app) fn albums_again(store: &Store) -> Vec<Effect> {
    vec![Effect::FetchAlbums { offset: store.albums.next_offset() }]
}

/// Release counts already on disk fill the artist rows: no HTTP.
pub(in crate::app) fn peek_releases(store: &Store) -> Vec<Effect> {
    let uris: Vec<Uri> =
        store.artists.items.iter().map(|a| a.uri.clone()).filter(|u| store.release_totals.get(u).is_none()).collect();
    if uris.is_empty() {
        vec![]
    } else {
        vec![Effect::PeekReleases { uris }]
    }
}

/// The query as Spotify gets it: words split by single spaces, so spacing
/// alone never makes a new query (or a new cache key).
pub(in crate::app) fn search_terms(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The search's next page.
pub(in crate::app) fn search_page(store: &mut Store, query: &str, cat: SearchCategory) -> Vec<Effect> {
    store.search.loading_more = true;
    vec![Effect::Search { query: search_terms(query), cat, offset: store.search.fetched }]
}

/// A query's first page: the results show as loading from here. Too short a one
/// isn't sent.
pub(in crate::app) fn first_search(store: &mut Store, query: &str, cat: SearchCategory) -> Vec<Effect> {
    if search_terms(query).len() < 2 {
        return vec![];
    }
    store.search.results = Loadable::Loading;
    vec![Effect::Search { query: search_terms(query), cat, offset: 0 }]
}

pub(in crate::app) fn first_page(uri: Uri) -> Vec<Effect> {
    vec![page_at(uri, 0)]
}

pub(in crate::app) fn page_at(context: Uri, offset: u32) -> Effect {
    Effect::FetchTracks { context, offset }
}

/// The play queue's next page.
pub(in crate::app) fn queue_page(queue: &mut Paged<Track>, context: Uri) -> Vec<Effect> {
    queue.loading = true;
    vec![Effect::FetchTracks { context, offset: queue.next_offset() }]
}

/// The next page of a track list held, unless it's all here or on its way.
pub(in crate::app) fn more_tracks(store: &mut Store, context: Uri) -> Vec<Effect> {
    let Some(list) = store.get_mut(&context).filter(|l| l.has_more() && !l.loading) else { return vec![] };
    list.loading = true;
    vec![Effect::FetchTracks { offset: list.next_offset(), context }]
}

/// `:refresh` on a list that loaded: has it changed elsewhere?
pub(in crate::app) fn ask_recheck(sync: &mut Sync, songs: Option<Uri>) -> Vec<Effect> {
    sync.recheck = Some(Recheck::default());
    vec![match songs {
        Some(uri) => Effect::RecheckList { uri },
        None => Effect::RecheckPlaylists,
    }]
}

/// A page of tracks or a cover on its way isn't asked for again, however it
/// came to be wanted: its reply serves. Applied once, to what leaves the reducer.
pub(in crate::app) fn once(sync: &mut Sync, mut effects: Vec<Effect>) -> Vec<Effect> {
    effects.retain(|e| match e {
        Effect::FetchTracks { context, offset } => sync.fetching.insert((context.clone(), *offset)),
        Effect::FetchCover { url } => {
            !sync.cover_asks.contains_key(url) && sync.cover_asks.insert(url.clone(), false).is_none()
        }
        _ => true,
    });
    effects
}

/// An album or artist opened, when nothing here says whether it's saved or
/// followed: one check.
pub(in crate::app) fn check_saved(sync: &mut Sync, store: &Store, uri: &str) -> Option<Effect> {
    if !["spotify:album:", "spotify:artist:", "spotify:track:"].iter().any(|kind| uri.starts_with(kind)) {
        return None;
    }
    (store.library_says(uri).is_none() && sync.checking.insert(uri.into()))
        .then(|| Effect::CheckSaved { uri: uri.into() })
}

/// Read a changed list again in the background, after any that wait already.
pub(in crate::app) fn queue_update(sync: &mut Sync, uri: Uri) {
    match sync.updates.iter_mut().find(|u| u.uri == uri) {
        Some(update) => update.restart(),
        None => sync.updates.push_back(Update { uri, new: Listing::empty(), quiet: false }),
    }
}

/// The next page of the first list being updated: one call at a time, none
/// while a library change is on its way.
pub(in crate::app) fn next_update(sync: &mut Sync, changing: bool) -> Vec<Effect> {
    let Some(Update { uri, new, .. }) = sync.updates.front_mut().filter(|u| !u.new.loading && !changing) else {
        return vec![];
    };
    new.loading = true;
    vec![Effect::UpdateTracks { context: uri.clone(), offset: new.next_offset() }]
}

/// One read for all that's waiting: one at a time, and none while a library
/// change is on its way.
pub(in crate::app) fn read_liked(sync: &mut Sync, changing: bool) -> Vec<Effect> {
    if sync.liked_pushed.is_empty() || sync.liked_reading.is_some() || changing {
        return vec![];
    }
    let songs = std::mem::take(&mut sync.liked_pushed);
    sync.liked_reading = Some(LikedReading { songs: songs.clone(), crossed: false });
    vec![Effect::ReadLiked { songs }]
}

/// The next page of an artist's releases, as `filter` shows them.
pub(in crate::app) fn next_releases(store: &mut Store, uri: &Uri, filter: ReleaseFilter) -> Vec<Effect> {
    let data = store.releases.entry(uri.clone()).or_default();
    // Read on from the filter's own group, so its exact total comes with this call.
    if data.source(filter).is_none() {
        if let Some(kind) = filter.group() {
            data.seed_group(kind);
        }
    }
    let group: Option<ReleaseKind> = data.source(filter);
    let list = data.shown_mut(filter);
    list.loading = true;
    vec![Effect::FetchReleases { uri: uri.clone(), group, offset: list.items.len() as u32 }]
}

/// The shown list's first page, if missing or past its TTL: one call.
pub(in crate::app) fn load_releases(store: &mut Store, uri: &Uri, filter: ReleaseFilter) -> Vec<Effect> {
    let data = store.releases.entry(uri.clone()).or_default();
    if !data.stale(filter) || data.shown(filter).is_some_and(|list| list.loading) {
        return vec![];
    }
    // Wait for the first page on its way: it may hold every release.
    if data.source(filter).is_some() && data.fetched_at().is_none() && data.releases.loading {
        return vec![];
    }
    let group = data.source(filter);
    data.shown_mut(filter).loading = true;
    vec![Effect::FetchReleases { uri: uri.clone(), group, offset: 0 }]
}

pub(in crate::app) fn want_cover(store: &Store, url: Option<&str>) -> Option<Effect> {
    let url = url?;
    if url.is_empty() || store.covers.contains(url) {
        return None;
    }
    Some(Effect::FetchCover { url: url.into() })
}

pub(in crate::app) fn batch_reply(sync: &mut Sync, url: &str, downloaded: bool) {
    if sync.cover_batch.remove(url) && downloaded {
        sync.cover_due = Some(Instant::now() + COVER_PAUSE);
    }
}

/// The next few missing covers of `urls`, which come nearest the cursor first
/// (image CDN, not the Web API).
pub(in crate::app) fn next_covers<'a>(
    sync: &mut Sync,
    store: &Store,
    urls: impl Iterator<Item = &'a str>,
) -> Vec<Effect> {
    let mut batch: Vec<&str> = Vec::new();
    for url in urls {
        if sync.cover_asks.contains_key(url) || batch.contains(&url) {
            continue;
        }
        if want_cover(store, Some(url)).is_some() {
            batch.push(url);
            if batch.len() == COVER_BATCH {
                break;
            }
        }
    }
    sync.cover_batch = batch.iter().map(|&url| url.into()).collect();
    batch.into_iter().map(|url| Effect::FetchCover { url: url.into() }).collect()
}

/// A background job: the length of the playlist at `uri`.
pub(in crate::app) fn start_length(sync: &mut Sync, uri: Uri) -> Vec<Effect> {
    sync.background = Some(Background::PlaylistLength { uri: uri.clone(), offset: 0, sum: Duration::ZERO });
    vec![Effect::FetchPlaylistLengths { uri, offset: 0 }]
}

/// The list's items nearest the cursor first: the cursor, then one below,
/// one above, and so on, up to `BACKGROUND_WINDOW` rows away.
pub(in crate::app) fn near_cursor<T>(rows: Rows<'_, T>) -> impl Iterator<Item = &T> {
    let Rows { list, selected: sel, .. } = rows;
    let len = list.items.len();
    (0..=BACKGROUND_WINDOW)
        .flat_map(move |d| [Some(sel + d), if d > 0 { sel.checked_sub(d) } else { None }])
        .flatten()
        .filter(move |&i| i < len)
        .map(move |i| &list.items[i])
}

/// A page of a playlist's length, `None` when it failed. Returns what to ask
/// next, and whether the job is over so another may start.
pub(in crate::app) fn playlist_length_page(
    sync: &mut Sync,
    store: &mut Store,
    logged_in: bool,
    uri: Uri,
    offset: u32,
    page: Option<LengthPage>,
) -> (Vec<Effect>, bool) {
    let Some(Background::PlaylistLength { uri: job, offset: at, sum }) = &mut sync.background else {
        return (vec![], false);
    };
    if *job != uri || *at != offset {
        return (vec![], false);
    }
    let length = match page {
        // Refused login: nothing was learned, so ask again once logged in.
        None if !logged_in => {
            sync.background = None;
            return (vec![], false);
        }
        None => None,
        Some(page) => {
            if let Some(p) = store.playlists.items.iter_mut().find(|p| p.uri == uri) {
                p.track_count = page.total;
            }
            *sum += page.length;
            *at += page.fetched;
            if page.total > LENGTH_MAX_TRACKS {
                None
            } else if page.fetched > 0 && *at < page.total {
                return (vec![Effect::FetchPlaylistLengths { uri, offset: *at }], false);
            } else {
                Some(*sum)
            }
        }
    };
    store.playlist_lengths.put(&uri, length);
    sync.background = None;
    (vec![], true)
}
