//! Where spotui was left, for the next start: the song, the page and the
//! library panel. A search isn't kept: it opens on Liked Songs.

use crate::app::model::{Connection, Track, Uri};
use crate::app::nav::cursor::searching;
use crate::app::nav::filter::{ReleaseFilter, Sort};
use crate::app::nav::open::{open_artist, open_context};
use crate::app::nav::{ArtistPage, LibraryMode, Pane, Screen, Under};
use crate::app::player::transport::reload;
use crate::app::reducer::apply_action;
use crate::app::reducer::covers::want_cover;
use crate::app::store::{Cursor, Listing, Paged};
use crate::app::{model, Action, AppState, Effect};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub song: Option<Song>,
    pub page: Shown,
    /// What Esc goes back to from the page.
    pub trail: Vec<Uri>,
    /// The artist page shown, and those Esc or `g` lead to.
    pub artists: Vec<ArtistView>,
    pub library: LibraryMode,
    /// The row under the library's cursor.
    pub library_row: Option<Uri>,
    pub library_filters: [String; 3],
    pub library_focused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shown {
    #[default]
    Home,
    List {
        uri: Uri,
        /// The song under the cursor, and its place.
        song: Option<Uri>,
        at: usize,
        name_filter: String,
        sort: Option<Sort>,
    },
    Artist(Uri),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    pub track: Track,
    pub position_ms: u64,
    /// The list it plays from, and what's needed to go on in it.
    pub context: Uri,
    pub name: Option<String>,
    pub queue: Vec<Track>,
    pub at: usize,
    pub total: u32,
    pub skipped: i32,
    pub sort: Option<Sort>,
    pub play_order: Vec<usize>,
    pub shuffle_order: Vec<usize>,
    pub shuffle_cursor: usize,
    pub trail: Vec<Uri>,
    pub search_query: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistView {
    pub uri: Uri,
    pub name: String,
    pub filter: ReleaseFilter,
    pub name_filter: String,
    pub sort: Option<Sort>,
    /// The card under the cursor.
    pub at: usize,
}

/// What's restored once the reply it needs is in.
#[derive(Default)]
pub struct Pending {
    /// A playlist whose songs wait for the playlist list: with its
    /// `snapshot_id` known, the stored ones serve.
    pub list: Option<Uri>,
    /// The track list's cursor: (list, song, place).
    pub song: Option<(Uri, Uri, usize)>,
    /// An artist page's type filter and cursor, set on its first releases:
    /// filtering earlier would read the filter's own listing.
    pub artists: HashMap<Uri, (ReleaseFilter, usize)>,
    pub library_row: Option<Uri>,
    /// The last session's song is loaded paused: failing, it mustn't start
    /// another.
    pub held: bool,
}

pub(in crate::app) const SEARCH: &str = "spotui:search";

/// Where things are now. Anything still on its way back keeps its saved value.
pub fn snapshot(state: &AppState) -> Session {
    let page = shown(state);
    // A search isn't kept, nor what led to it.
    let trimmed = |trail: &[Uri]| {
        let from = trail.iter().rposition(|uri| uri == SEARCH).map_or(0, |i| i + 1);
        trail[from..].to_vec()
    };
    let trail = if page == Shown::Home { vec![] } else { trimmed(&state.nav.back) };
    let song = song(state).map(|song| Song { trail: trimmed(&song.trail), ..song });
    let mut artists: Vec<ArtistView> = vec![];
    let on_page = match &page {
        Shown::Artist(uri) => Some(uri),
        Shown::Home | Shown::List { .. } => None,
    };
    for uri in trail.iter().chain(song.iter().flat_map(|s| &s.trail)).chain(on_page) {
        if !artists.iter().any(|a| a.uri == *uri) {
            artists.extend(artist_view(state, uri));
        }
    }
    let row = match state.nav.lib_mode {
        LibraryMode::Playlists => state.store.playlists.items.get(state.nav.lib_cursors[0].selected).map(|p| &p.uri),
        LibraryMode::Artists => state.store.artists.items.get(state.nav.lib_cursors[1].selected).map(|a| &a.uri),
        LibraryMode::Albums => state.store.albums.items.get(state.nav.lib_cursors[2].selected).map(|a| &a.uri),
    };
    Session {
        song,
        page,
        trail,
        artists,
        library: state.nav.lib_mode,
        library_row: state.pending.library_row.clone().or_else(|| row.cloned()),
        library_filters: state.nav.lib_filters.clone(),
        library_focused: state.nav.focus == Pane::Library,
    }
}

pub(in crate::app) fn shown(state: &AppState) -> Shown {
    if searching(state) {
        return Shown::Home;
    }
    match &state.nav.screen {
        Screen::Artist(page) => return Shown::Artist(page.uri.clone()),
        // The list or page behind the settings.
        Screen::Settings { under: Under::Artist(uri), .. } => return Shown::Artist(uri.clone()),
        Screen::Settings { .. } | Screen::Tracks(_) => {}
    }
    let Some(uri) = state.nav.list().map(str::to_string).filter(|uri| uri != SEARCH) else { return Shown::Home };
    let cursor = state.track_cursor();
    let (song, at) = match state.pending.song.as_ref().filter(|(list, ..)| *list == uri) {
        Some((_, song, at)) => (Some(song.clone()), *at),
        None => (state.songs().items.get(cursor.selected).map(|t| t.uri.clone()), cursor.selected),
    };
    // A sort still reading the list is dropped, as on leaving it.
    let sort = cursor.sort.filter(|_| !state.songs().has_more());
    Shown::List { uri, song, at, name_filter: state.nav.list_filter().to_string(), sort }
}

pub(in crate::app) fn artist_view(state: &AppState, uri: &str) -> Option<ArtistView> {
    let page = match &state.nav.screen {
        Screen::Artist(page) if page.uri == uri => page,
        _ => state.nav.pages.get(uri)?,
    };
    let (filter, at) = state.pending.artists.get(uri).copied().unwrap_or((page.filter, page.selected));
    let complete = page.with(state.store.discography(&page.uri)).fully_loaded();
    Some(ArtistView {
        uri: page.uri.clone(),
        name: page.name.clone(),
        filter,
        name_filter: page.name_filter.clone(),
        sort: page.sort.filter(|_| complete),
        at,
    })
}

pub(in crate::app) fn song(state: &AppState) -> Option<Song> {
    let track = state.player.track.clone()?;
    let context = state.player.context.clone()?;
    let queue = &state.player.queue;
    Some(Song {
        track,
        position_ms: state.player.display_progress().as_millis() as u64,
        search_query: state.search_query.clone().filter(|_| context == SEARCH),
        context,
        name: state.player.name.clone(),
        queue: queue.items.clone(),
        at: queue.selected,
        total: queue.total,
        skipped: queue.skipped,
        sort: queue.sort,
        play_order: state.player.play_order.clone(),
        shuffle_order: state.player.shuffle_order.clone(),
        shuffle_cursor: state.player.shuffle_cursor,
        trail: state.player.back.clone(),
    })
}

pub(in crate::app) fn restore(state: &mut AppState, saved: Session) -> Vec<Effect> {
    state.nav.lib_filters = saved.library_filters;
    let mut fx = apply_action(state, Action::SetLibraryMode(saved.library));
    state.pending.library_row = saved.library_row;
    state.nav.focus = if saved.library_focused { Pane::Library } else { Pane::Tracks };
    for a in saved.artists {
        let mut page = ArtistPage::new(a.uri.clone(), a.name);
        page.name_filter = a.name_filter;
        page.sort = a.sort;
        state.pending.artists.insert(a.uri.clone(), (a.filter, a.at));
        state.nav.pages.insert(a.uri, page);
    }
    state.nav.back = saved.trail;
    match saved.page {
        Shown::Home => fx.extend(open_context(state, model::LIKED_URI.into())),
        Shown::Artist(uri) => fx.extend(open_artist(state, uri, true)),
        Shown::List { uri, song, at, name_filter, sort } => {
            if uri.starts_with("spotify:playlist:") {
                state.nav.show_list(uri.clone());
                state.store.put(&uri, Listing::awaited());
                state.pending.list = Some(uri.clone());
            } else {
                fx.extend(open_context(state, uri.clone()));
            }
            state.nav.cursors.insert(uri.clone(), Cursor { selected: at, sort });
            state.nav.set_list_filter(name_filter);
            state.pending.song = song.map(|song| (uri, song, at));
        }
    }
    if let Some(song) = saved.song {
        fx.extend(restore_song(state, song));
    }
    fx
}

/// Loaded paused where it was: nothing plays by itself. No Web API call.
pub(in crate::app) fn restore_song(state: &mut AppState, song: Song) -> Vec<Effect> {
    let uri = song.track.uri.clone();
    let cover = song.track.cover_url.clone();
    state.player.progress = Duration::from_millis(song.position_ms).min(song.track.duration);
    state.player.transport.set_playing(false);
    state.player.track = Some(song.track);
    state.player.context = Some(song.context);
    state.player.name = song.name;
    state.player.back = song.trail;
    state.search_query = song.search_query;
    let len = song.queue.len();
    let queue = Listing { skipped: song.skipped, ..Listing::of(song.queue, song.total) };
    state.player.queue = Paged { list: queue, selected: song.at, sort: song.sort };
    // The file can be edited by hand: an order that doesn't fit is left out.
    let fits = |order: &[usize]| order.len() == len && order.iter().all(|&i| i < len);
    state.player.play_order = if fits(&song.play_order) { song.play_order } else { vec![] };
    if state.player.shuffle {
        if fits(&song.shuffle_order) && song.shuffle_cursor < len {
            (state.player.shuffle_order, state.player.shuffle_cursor) = (song.shuffle_order, song.shuffle_cursor);
        } else {
            state.player.rebuild_shuffle();
        }
    }
    state.player.upcoming = state.player.next_songs(10);
    state.pending.held = true;
    // Still connecting: it loads once the stream is up.
    let mut fx = if state.connection == Connection::Online { reload(state, uri) } else { vec![] };
    fx.extend(want_cover(state, cover.as_deref()));
    fx
}

/// The playlist list is in (or couldn't be read): ask for the waiting songs,
/// unless another list was opened meanwhile.
pub(in crate::app) fn waiting_list(state: &mut AppState) -> Vec<Effect> {
    let Some(uri) = state.pending.list.take() else { return vec![] };
    if state.nav.list() != Some(uri.as_str()) {
        return vec![];
    }
    vec![Effect::FetchTracks { context: uri, offset: 0 }]
}

/// Put the track list's cursor back on its song, once the list is as it shows.
pub(in crate::app) fn song_back(state: &mut AppState) {
    let Some((list, song, at)) = &state.pending.song else { return };
    let sorting = state.track_cursor().sort.is_some() && state.songs().has_more();
    if state.nav.list() != Some(list.as_str()) || sorting {
        return;
    }
    let items = &state.songs().items;
    let there = items.get(*at).filter(|t| t.uri == *song).map(|_| *at);
    let found = there.or_else(|| items.iter().position(|t| t.uri == *song));
    let to = found.unwrap_or_else(|| (*at).min(items.len().saturating_sub(1)));
    state.select_song(to);
    state.pending.song = None;
}

/// The library list `mode` came in: the cursor back on its row.
pub(in crate::app) fn row_back(state: &mut AppState, mode: LibraryMode) {
    if state.nav.lib_mode != mode {
        return;
    }
    let Some(row) = state.pending.library_row.take() else { return };
    match mode {
        LibraryMode::Playlists => select_row(&state.store.playlists, &mut state.nav.lib_cursors[0], |p| p.uri == row),
        LibraryMode::Artists => select_row(&state.store.artists, &mut state.nav.lib_cursors[1], |a| a.uri == row),
        LibraryMode::Albums => select_row(&state.store.albums, &mut state.nav.lib_cursors[2], |a| a.uri == row),
    }
}

pub(in crate::app) fn select_row<T>(list: &Listing<T>, cursor: &mut Cursor, is_it: impl Fn(&T) -> bool) {
    if let Some(i) = list.items.iter().position(is_it) {
        cursor.selected = i;
    }
}
