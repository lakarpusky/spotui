//! The only code that asks for data. Features say what they need; it compares
//! that with the store and what's already on its way.

use crate::app::action::Edit;
use crate::app::app::{set_notice, WebLogin};
use crate::app::model::{Loadable, Track, Uri};
use crate::app::nav::cursor::cursor;
use crate::app::nav::filter::shows;
use crate::app::nav::open::artist_page_mut;
use crate::app::nav::search::{clear_search_results, search_terms, SEARCH_MARGIN};
use crate::app::nav::{LibraryMode, Overlay, Pane, Screen};
use crate::app::ports::{LengthPage, LENGTH_MAX_TRACKS};
use crate::app::store::pages::no_longer_coming;
use crate::app::store::{Listing, Rows, Search};
use crate::app::{App, Effect};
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

/// A library list, the first time it's shown and again if that failed. One
/// already on its way is never asked twice.
pub(in crate::app) fn library(state: &mut App, mode: LibraryMode) -> Vec<Effect> {
    let (held, loading) = match mode {
        LibraryMode::Playlists => (!state.store.playlists.items.is_empty(), state.store.playlists.loading),
        LibraryMode::Artists => (!state.store.artists.items.is_empty(), state.store.artists.loading),
        LibraryMode::Albums => (!state.store.albums.items.is_empty(), state.store.albums.loading),
    };
    if held || loading {
        return vec![];
    }
    match mode {
        LibraryMode::Playlists => next_playlists(state),
        LibraryMode::Artists => next_artists(state),
        LibraryMode::Albums => next_albums(state),
    }
}

pub(in crate::app) fn next_playlists(state: &mut App) -> Vec<Effect> {
    let list = &mut state.store.playlists;
    list.loading = true;
    vec![Effect::FetchPlaylists { offset: list.items.len() as u32 }]
}

/// Followed artists page by the last one's id.
pub(in crate::app) fn next_artists(state: &mut App) -> Vec<Effect> {
    let list = &mut state.store.artists;
    list.loading = true;
    vec![Effect::FetchArtists { after: list.items.last().map(|a| a.uri.clone()) }]
}

pub(in crate::app) fn next_albums(state: &mut App) -> Vec<Effect> {
    let list = &mut state.store.albums;
    list.loading = true;
    vec![Effect::FetchAlbums { offset: list.items.len() as u32 }]
}

/// The page on its way was asked for before an edit moved where it starts.
pub(in crate::app) fn albums_again(state: &App) -> Vec<Effect> {
    vec![Effect::FetchAlbums { offset: state.store.albums.next_offset() }]
}

/// Release counts already on disk fill the artist rows: no HTTP.
pub(in crate::app) fn peek_releases(state: &App) -> Vec<Effect> {
    let uris: Vec<Uri> = state
        .store
        .artists
        .items
        .iter()
        .map(|a| a.uri.clone())
        .filter(|u| state.store.release_totals.get(u).is_none())
        .collect();
    if uris.is_empty() {
        vec![]
    } else {
        vec![Effect::PeekReleases { uris }]
    }
}

/// The search's next page.
pub(in crate::app) fn search_page(state: &mut App) -> Vec<Effect> {
    let Overlay::Search { query, category, .. } = &state.nav.overlay else { return vec![] };
    state.store.search.loading_more = true;
    vec![Effect::Search { query: search_terms(query), cat: *category, offset: state.store.search.fetched }]
}

pub(in crate::app) fn first_page(uri: Uri) -> Vec<Effect> {
    vec![Effect::FetchTracks { context: uri, offset: 0 }]
}

/// The list on screen, after its first page failed.
pub(in crate::app) fn reload_list(state: &mut App) -> Vec<Effect> {
    let Some(uri) = state.nav.list().map(Uri::from) else { return vec![] };
    if let Some(list) = state.songs_mut() {
        list.loading = true;
    }
    first_page(uri)
}

/// The play queue's next page.
pub(in crate::app) fn queue_page(state: &mut App, context: Uri) -> Vec<Effect> {
    state.player.queue.loading = true;
    vec![Effect::FetchTracks { context, offset: state.player.queue.next_offset() }]
}

/// `:refresh` on a list that loaded: has it changed elsewhere?
pub(in crate::app) fn ask_recheck(state: &mut App, songs: Option<Uri>) -> Vec<Effect> {
    state.sync.recheck = Some(Recheck::default());
    vec![match songs {
        Some(uri) => Effect::RecheckList { uri },
        None => Effect::RecheckPlaylists,
    }]
}

/// A page of tracks or a cover on its way isn't asked for again, however it
/// came to be wanted: its reply serves. Applied once, to what leaves the reducer.
pub(in crate::app) fn once(state: &mut App, mut effects: Vec<Effect>) -> Vec<Effect> {
    effects.retain(|e| match e {
        Effect::FetchTracks { context, offset } => state.sync.fetching.insert((context.clone(), *offset)),
        Effect::FetchCover { url } => {
            !state.sync.cover_asks.contains_key(url) && state.sync.cover_asks.insert(url.clone(), false).is_none()
        }
        _ => true,
    });
    effects
}

/// Each move pushes `page_due` out; `Tick` asks for the page once it passes,
/// so fast scrolling costs nothing until it slows.
pub(in crate::app) fn rest_then_page(state: &mut App, before: (u8, usize)) -> Vec<Effect> {
    let now = cursor(state);
    // A key at the end asks for more too. Pages never load on their own.
    if now != before || state.sync.page_due.is_none_or(|(_, list)| list != now.0) {
        state.sync.page_due = Some((Instant::now() + PAGE_IDLE, now.0));
    }
    vec![]
}

pub(in crate::app) fn page_in(state: &mut App) -> Vec<Effect> {
    if let Overlay::Search { selected, .. } = state.nav.overlay {
        let search = &state.store.search;
        let Loadable::Loaded(res) = &search.results else { return vec![] };
        if search.fetched < search.total && !search.loading_more && selected + SEARCH_MARGIN >= res.len() {
            return search_page(state);
        }
        return vec![];
    }
    let f = &state.nav.lib_filters[state.nav.lib_mode.index()];
    match state.nav.focus {
        Pane::Library => match state.nav.lib_mode {
            LibraryMode::Playlists => {
                if state.playlists().wants_more_matching(f, LOAD_MARGIN) {
                    return next_playlists(state);
                }
            }
            LibraryMode::Artists => {
                if state.artists().wants_more_matching(f, LOAD_MARGIN) {
                    return next_artists(state);
                }
            }
            LibraryMode::Albums => {
                if state.albums().wants_more_matching(f, LOAD_MARGIN) {
                    return next_albums(state);
                }
            }
        },
        Pane::Tracks => match state.nav.screen {
            Screen::Artist(_) => return more_releases(state),
            Screen::Tracks(_) if state.rows().wants_more_matching(state.nav.list_filter(), LOAD_MARGIN) => {
                return request_more_tracks(state);
            }
            Screen::Tracks(_) | Screen::Settings { .. } => {}
        },
    }
    vec![]
}

pub(in crate::app) fn request_more_tracks(state: &mut App) -> Vec<Effect> {
    let Some(context) = state.nav.list().map(Uri::from) else { return vec![] };
    let Some(list) = state.store.get_mut(&context).filter(|l| l.has_more() && !l.loading) else { return vec![] };
    list.loading = true;
    vec![Effect::FetchTracks { offset: list.next_offset(), context }]
}

/// An album or artist opened, when nothing here says whether it's saved or
/// followed: one check.
pub(in crate::app) fn check_saved(state: &mut App, uri: &str) -> Option<Effect> {
    if !["spotify:album:", "spotify:artist:", "spotify:track:"].iter().any(|kind| uri.starts_with(kind)) {
        return None;
    }
    (state.store.library_says(uri).is_none() && state.sync.checking.insert(uri.into()))
        .then(|| Effect::CheckSaved { uri: uri.into() })
}

/// Read a changed list again in the background, after any that wait already.
/// The songs here stay up until it's in.
pub(in crate::app) fn start_update(state: &mut App, uri: Uri) -> Vec<Effect> {
    match state.sync.updates.iter_mut().find(|u| u.uri == uri) {
        Some(update) => update.restart(),
        None => state.sync.updates.push_back(Update { uri, new: Listing::empty(), quiet: false }),
    }
    set_notice(state, "↻", "There are new changes. Updating in the background.".into());
    next_update(state)
}

pub(in crate::app) fn updating(state: &App, uri: &str) -> bool {
    state.sync.updates.iter().any(|u| u.uri == uri)
}

/// The next page of the first list being updated: one call at a time, none
/// while a library change is on its way.
pub(in crate::app) fn next_update(state: &mut App) -> Vec<Effect> {
    let Some(Update { uri, new, .. }) = state.sync.updates.front_mut().filter(|u| !u.new.loading && !state.changing)
    else {
        return vec![];
    };
    new.loading = true;
    vec![Effect::UpdateTracks { context: uri.clone(), offset: new.next_offset() }]
}

/// One read for all that's waiting: one at a time, and none while a library
/// change is on its way.
pub(in crate::app) fn read_liked(state: &mut App) -> Vec<Effect> {
    if state.sync.liked_pushed.is_empty() || state.sync.liked_reading.is_some() || state.changing {
        return vec![];
    }
    let songs = std::mem::take(&mut state.sync.liked_pushed);
    state.sync.liked_reading = Some(LikedReading { songs: songs.clone(), crossed: false });
    vec![Effect::ReadLiked { songs }]
}

/// The page at `offset` was on its way when its list was edited: ask for it
/// where it starts now. One call when both lists wait for the same page.
pub(in crate::app) fn read_again(state: &mut App, ctx: &Uri, offset: u32) -> Vec<Effect> {
    let mut starts = Vec::new();
    let on_screen = state.nav.list() == Some(ctx.as_str());
    if let Some(list) = state.store.get_mut(ctx).filter(|_| on_screen) {
        if list.outdated.take_if(|at| *at == offset).is_some() {
            starts.push(list.next_offset());
        }
    }
    let queued = state.player.context.as_ref() == Some(ctx);
    if queued && state.player.queue.outdated.take_if(|at| *at == offset).is_some() {
        starts.push(state.player.queue.next_offset());
        if !on_screen {
            no_longer_coming(state, ctx, offset);
        }
    }
    starts.dedup();
    starts.into_iter().map(|offset| Effect::FetchTracks { context: ctx.clone(), offset }).collect()
}

pub(in crate::app) fn wants_more_releases(state: &App) -> bool {
    let margin = RELEASE_MARGIN.max(state.nav.artist_cols as usize);
    let Screen::Artist(page) = &state.nav.screen else { return false };
    let page = page.with(state.store.discography(&page.uri));
    // Name-filtered, more is read only from the last match.
    let margin = if page.name_filter.is_empty() { margin } else { 1 };
    page.shown().is_some_and(|list| !list.loading)
        && !page.fully_loaded()
        && page.selected + margin >= page.choices().len()
}

pub(in crate::app) fn more_releases(state: &mut App) -> Vec<Effect> {
    if !wants_more_releases(state) {
        return vec![];
    }
    next_releases(state)
}

/// A sort needs every release the filters leave room for: the next page of them,
/// one at a time.
pub(in crate::app) fn read_to_sort(state: &mut App) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let page = page.with(state.store.discography(&page.uri));
    if page.sort.is_none() || page.fully_loaded() || page.shown().is_none_or(|list| list.loading) {
        return vec![];
    }
    next_releases(state)
}

pub(in crate::app) fn next_releases(state: &mut App) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let data = state.store.releases.entry(page.uri.clone()).or_default();
    // Read on from the filter's own group, so its exact total comes with this call.
    if data.source(page.filter).is_none() {
        if let Some(kind) = page.filter.group() {
            data.seed_group(kind);
        }
    }
    let (uri, group) = (page.uri.clone(), data.source(page.filter));
    let list = data.shown_mut(page.filter);
    list.loading = true;
    vec![Effect::FetchReleases { uri, group, offset: list.items.len() as u32 }]
}

/// The shown list's first page, if missing or past its TTL: one call.
pub(in crate::app) fn load_releases(state: &mut App) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let data = state.store.releases.entry(page.uri.clone()).or_default();
    let filter = page.filter;
    if !data.stale(filter) || data.shown(filter).is_some_and(|list| list.loading) {
        return vec![];
    }
    // Wait for the first page on its way: it may hold every release.
    if data.source(filter).is_some() && data.fetched_at().is_none() && data.releases.loading {
        return vec![];
    }
    let (uri, group) = (page.uri.clone(), data.source(filter));
    data.shown_mut(filter).loading = true;
    vec![Effect::FetchReleases { uri, group, offset: 0 }]
}

/// The search box's query, once typing has paused (`search_due` has passed).
pub(in crate::app) fn due_search(state: &mut App) -> Vec<Effect> {
    if state.sync.search_due.is_none_or(|due| Instant::now() < due) {
        return vec![];
    }
    send_search(state)
}

/// Send the pending query now: the results show as loading only from here.
pub(in crate::app) fn send_search(state: &mut App) -> Vec<Effect> {
    state.sync.search_due = None;
    clear_search_results(state);
    match &state.nav.overlay {
        Overlay::Search { query, category, .. } if search_terms(query).len() >= 2 => {
            state.store.search.results = Loadable::Loading;
            vec![Effect::Search { query: search_terms(query), cat: *category, offset: 0 }]
        }
        _ => vec![],
    }
}

pub(in crate::app) fn want_cover(state: &App, url: Option<&str>) -> Option<Effect> {
    let url = url?;
    if url.is_empty() || state.store.covers.contains(url) {
        return None;
    }
    Some(Effect::FetchCover { url: url.into() })
}

pub(in crate::app) fn batch_reply(state: &mut App, url: &str, downloaded: bool) {
    if state.sync.cover_batch.remove(url) && downloaded {
        state.sync.cover_due = Some(Instant::now() + COVER_PAUSE);
    }
}

/// The next few missing covers of the artist page on screen, nearest the cursor
/// first (image CDN, not the Web API). One batch at a time.
pub(in crate::app) fn next_covers(state: &mut App) -> Vec<Effect> {
    if !state.sync.cover_batch.is_empty() || state.sync.cover_due.is_some_and(|due| Instant::now() < due) {
        return vec![];
    }
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let page = page.with(state.store.discography(&page.uri));
    let Some(list) = page.shown() else { return vec![] };
    let cards = page.choices();
    let mut near: Vec<usize> = (0..cards.len()).collect();
    near.sort_by_key(|&i| i.abs_diff(page.selected));
    let mut batch = Vec::new();
    for i in near.into_iter().take(COVER_WANTED) {
        let Some(url) = list.items[cards[i]].cover_url.as_deref() else { continue };
        if state.sync.cover_asks.contains_key(url) || batch.iter().any(|b| b == url) {
            continue;
        }
        if want_cover(state, Some(url)).is_some() {
            batch.push(url.to_string());
            if batch.len() == COVER_BATCH {
                break;
            }
        }
    }
    state.sync.cover_batch = batch.iter().cloned().map(Into::into).collect();
    batch.into_iter().map(|url| Effect::FetchCover { url: url.into() }).collect()
}

/// Start the next background job unless one is running: the row nearest the
/// cursor, in the library list on screen, whose extra info isn't cached or
/// has gone stale.
pub(in crate::app) fn next_background(state: &mut App) -> Vec<Effect> {
    if state.sync.background.is_some() || !state.sync.updates.is_empty() || state.web_login != WebLogin::Good {
        return vec![];
    }
    let (job, effect) = match state.nav.lib_mode {
        LibraryMode::Playlists => {
            let f = state.nav.lib_filter();
            let Some(p) =
                near_cursor(state.playlists()).find(|p| shows(*p, f) && !state.store.playlist_lengths.is_fresh(&p.uri))
            else {
                return vec![];
            };
            let uri = p.uri.clone();
            let job = Background::PlaylistLength { uri: uri.clone(), offset: 0, sum: Duration::ZERO };
            (job, Effect::FetchPlaylistLengths { uri, offset: 0 })
        }
        // Release counts cost two calls per artist on `/artists/{id}/albums`,
        // the endpoint Spotify blocks first. They come only from an opened
        // artist page's release list now.
        LibraryMode::Artists | LibraryMode::Albums => return vec![],
    };
    state.sync.background = Some(job);
    vec![effect]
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

pub(in crate::app) fn playlist_length_page(
    state: &mut App,
    uri: Uri,
    offset: u32,
    page: Option<LengthPage>,
) -> Vec<Effect> {
    let Some(Background::PlaylistLength { uri: job, offset: at, sum }) = &mut state.sync.background else {
        return vec![];
    };
    if *job != uri || *at != offset {
        return vec![];
    }
    let length = match page {
        // Refused login: nothing was learned, so ask again once logged in.
        None if state.web_login != WebLogin::Good => {
            state.sync.background = None;
            return vec![];
        }
        None => None,
        Some(page) => {
            if let Some(p) = state.store.playlists.items.iter_mut().find(|p| p.uri == uri) {
                p.track_count = page.total;
            }
            *sum += page.length;
            *at += page.fetched;
            if page.total > LENGTH_MAX_TRACKS {
                None
            } else if page.fetched > 0 && *at < page.total {
                return vec![Effect::FetchPlaylistLengths { uri, offset: *at }];
            } else {
                Some(*sum)
            }
        }
    };
    state.store.playlist_lengths.put(&uri, length);
    state.sync.background = None;
    next_background(state)
}

/// Only what waited for this request stops waiting; the rest is still on its way.
pub(in crate::app) fn failed(state: &mut App, effect: &Effect) {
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
            batch_reply(state, url, true);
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
