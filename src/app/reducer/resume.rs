//! Leaving and coming back: what's kept (`snapshot`) and how it returns.

use super::*;
use crate::app::session::{ArtistView, Session, Shown, Song};

const SEARCH: &str = "spotui:search";

/// Where things are now. Anything still on its way back keeps its saved value.
pub fn snapshot(state: &AppState) -> Session {
    let page = shown(state);
    // A search isn't kept, nor what led to it.
    let trimmed = |trail: &[Uri]| {
        let from = trail.iter().rposition(|uri| uri == SEARCH).map_or(0, |i| i + 1);
        trail[from..].to_vec()
    };
    let trail = if page == Shown::Home { vec![] } else { trimmed(&state.back) };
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
    let row = match state.lib_mode {
        LibraryMode::Playlists => state.store.playlists.items.get(state.lib_cursors[0].selected).map(|p| &p.uri),
        LibraryMode::Artists => state.store.artists.items.get(state.lib_cursors[1].selected).map(|a| &a.uri),
        LibraryMode::Albums => state.store.albums.items.get(state.lib_cursors[2].selected).map(|a| &a.uri),
    };
    Session {
        song,
        page,
        trail,
        artists,
        library: state.lib_mode,
        library_row: state.pending.library_row.clone().or_else(|| row.cloned()),
        library_filters: state.lib_filters.clone(),
        library_focused: state.focus == Pane::Library,
    }
}

fn shown(state: &AppState) -> Shown {
    if searching(state) {
        return Shown::Home;
    }
    match &state.view {
        View::Artist(page) => return Shown::Artist(page.uri.clone()),
        // The list or page behind the settings.
        View::Settings(SettingsPage { artist: Some(uri), .. }) => return Shown::Artist(uri.clone()),
        View::Settings(_) | View::Tracks => {}
    }
    let Some(uri) = state.active_context.clone().filter(|uri| uri != SEARCH) else { return Shown::Home };
    let cursor = state.track_cursor();
    let (song, at) = match state.pending.song.as_ref().filter(|(list, ..)| *list == uri) {
        Some((_, song, at)) => (Some(song.clone()), *at),
        None => (state.songs().items.get(cursor.selected).map(|t| t.uri.clone()), cursor.selected),
    };
    // A sort still reading the list is dropped, as on leaving it.
    let sort = cursor.sort.filter(|_| !state.songs().has_more());
    Shown::List { uri, song, at, name_filter: state.tracks_filter.clone(), sort }
}

fn artist_view(state: &AppState, uri: &str) -> Option<ArtistView> {
    let page = match &state.view {
        View::Artist(page) if page.uri == uri => page,
        _ => state.artist_pages.get(uri)?,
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

fn song(state: &AppState) -> Option<Song> {
    let track = state.playback.track.clone()?;
    let context = state.playing_context.clone()?;
    let queue = &state.play_queue;
    Some(Song {
        track,
        position_ms: state.display_progress().as_millis() as u64,
        search_query: state.search_query.clone().filter(|_| context == SEARCH),
        context,
        name: state.playing_name.clone(),
        queue: queue.items.clone(),
        at: queue.selected,
        total: queue.total,
        skipped: queue.skipped,
        sort: queue.sort,
        play_order: state.play_order.clone(),
        shuffle_order: state.shuffle_order.clone(),
        shuffle_cursor: state.shuffle_cursor,
        trail: state.playing_back.clone(),
    })
}

pub(super) fn restore(state: &mut AppState, saved: Session) -> Vec<Effect> {
    state.lib_filters = saved.library_filters;
    let mut fx = apply_action(state, Action::SetLibraryMode(saved.library));
    state.pending.library_row = saved.library_row;
    state.focus = if saved.library_focused { Pane::Library } else { Pane::Tracks };
    for a in saved.artists {
        let mut page = ArtistPage::new(a.uri.clone(), a.name);
        page.name_filter = a.name_filter;
        page.sort = a.sort;
        state.pending.artists.insert(a.uri.clone(), (a.filter, a.at));
        state.artist_pages.insert(a.uri, page);
    }
    state.back = saved.trail;
    match saved.page {
        Shown::Home => fx.extend(open_context(state, model::LIKED_URI.into())),
        Shown::Artist(uri) => fx.extend(open_artist(state, uri, true)),
        Shown::List { uri, song, at, name_filter, sort } => {
            if uri.starts_with("spotify:playlist:") {
                state.active_context = Some(uri.clone());
                state.store.put(&uri, Listing::awaited());
                state.pending.list = Some(uri.clone());
            } else {
                fx.extend(open_context(state, uri.clone()));
            }
            state.cursors.insert(uri.clone(), Cursor { selected: at, sort });
            state.tracks_filter = name_filter;
            state.pending.song = song.map(|song| (uri, song, at));
        }
    }
    if let Some(song) = saved.song {
        fx.extend(restore_song(state, song));
    }
    fx
}

/// Loaded paused where it was: nothing plays by itself. No Web API call.
fn restore_song(state: &mut AppState, song: Song) -> Vec<Effect> {
    let uri = song.track.uri.clone();
    let cover = song.track.cover_url.clone();
    state.playback.progress = Duration::from_millis(song.position_ms).min(song.track.duration);
    state.playback.is_playing = false;
    state.playback.track = Some(song.track);
    state.playing_context = Some(song.context);
    state.playing_name = song.name;
    state.playing_back = song.trail;
    state.search_query = song.search_query;
    let len = song.queue.len();
    let queue = Listing { skipped: song.skipped, ..Listing::of(song.queue, song.total) };
    state.play_queue = Paged { list: queue, selected: song.at, sort: song.sort };
    // The file can be edited by hand: an order that doesn't fit is left out.
    let fits = |order: &[usize]| order.len() == len && order.iter().all(|&i| i < len);
    state.play_order = if fits(&song.play_order) { song.play_order } else { vec![] };
    if state.playback.shuffle {
        if fits(&song.shuffle_order) && song.shuffle_cursor < len {
            (state.shuffle_order, state.shuffle_cursor) = (song.shuffle_order, song.shuffle_cursor);
        } else {
            rebuild_shuffle_order(state);
        }
    }
    state.queue = upcoming(state, 10);
    state.pending.held = true;
    // Still connecting: it loads once the stream is up.
    let mut fx = if state.connection == Connection::Online { reload(state, uri) } else { vec![] };
    fx.extend(want_cover(state, cover.as_deref()));
    fx
}

/// The playlist list is in (or couldn't be read): ask for the waiting songs,
/// unless another list was opened meanwhile.
pub(super) fn waiting_list(state: &mut AppState) -> Vec<Effect> {
    let Some(uri) = state.pending.list.take() else { return vec![] };
    if state.active_context.as_ref() != Some(&uri) {
        return vec![];
    }
    vec![Effect::FetchTracks { context: uri, offset: 0 }]
}

/// Put the track list's cursor back on its song, once the list is as it shows.
pub(super) fn song_back(state: &mut AppState) {
    let Some((list, song, at)) = &state.pending.song else { return };
    let sorting = state.track_cursor().sort.is_some() && state.songs().has_more();
    if state.active_context.as_ref() != Some(list) || sorting {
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
pub(super) fn row_back(state: &mut AppState, mode: LibraryMode) {
    if state.lib_mode != mode {
        return;
    }
    let Some(row) = state.pending.library_row.take() else { return };
    match mode {
        LibraryMode::Playlists => select_row(&state.store.playlists, &mut state.lib_cursors[0], |p| p.uri == row),
        LibraryMode::Artists => select_row(&state.store.artists, &mut state.lib_cursors[1], |a| a.uri == row),
        LibraryMode::Albums => select_row(&state.store.albums, &mut state.lib_cursors[2], |a| a.uri == row),
    }
}

fn select_row<T>(list: &Listing<T>, cursor: &mut Cursor, is_it: impl Fn(&T) -> bool) {
    if let Some(i) = list.items.iter().position(is_it) {
        cursor.selected = i;
    }
}
