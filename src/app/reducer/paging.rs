//! Moving the cursor, and reading more once it rests.

use super::*;

pub(super) fn move_selection(state: &mut AppState, delta: i32) -> Vec<Effect> {
    let before = cursor(state);
    if let Overlay::Search { selected, .. } = &mut state.overlay {
        let search = &state.store.search;
        let Loadable::Loaded(res) = &search.results else { return vec![] };
        *selected = step(*selected, res.len(), delta, search.fetched >= search.total);
    } else {
        match state.focus {
            Pane::Library => {
                move_library(state, delta);
                state.pending.library_row = None; // the user is choosing now
            }
            Pane::Tracks => match &mut state.view {
                View::Artist(page) => {
                    page.move_rows(state.store.discography(&page.uri), delta, state.artist_cols as usize)
                }
                View::Tracks => {
                    if !state.songs().items.is_empty() {
                        state.go_to_song = None; // the user is choosing now
                        state.pending.song = None;
                    }
                    let to = state.rows().moved(&state.tracks_filter, delta);
                    state.select_song(to);
                }
                View::Settings(page) => page.selected = step(page.selected, Row::ALL.len(), delta, true),
            },
        }
    }
    rest_then_page(state, before)
}

/// The library list on screen's cursor, moved among what its filter shows.
pub(in crate::app) fn move_library(state: &mut AppState, delta: i32) {
    let f = state.lib_filter();
    let to = match state.lib_mode {
        LibraryMode::Playlists => state.playlists().moved(f, delta),
        LibraryMode::Artists => state.artists().moved(f, delta),
        LibraryMode::Albums => state.albums().moved(f, delta),
    };
    state.lib_cursors[state.lib_mode.index()].selected = to;
}

/// The search is open: its keys never reach the list hidden behind it.
pub(super) fn searching(state: &AppState) -> bool {
    matches!(state.overlay, Overlay::Search { .. })
}

/// Which list the keys move, and where it is.
pub(super) fn cursor(state: &AppState) -> (u8, usize) {
    if let (Overlay::Search { selected, .. }, Loadable::Loaded(_)) = (&state.overlay, &state.store.search.results) {
        return (0, *selected);
    }
    match state.focus {
        Pane::Library => match state.lib_mode {
            LibraryMode::Playlists => (1, state.lib_cursors[0].selected),
            LibraryMode::Artists => (2, state.lib_cursors[1].selected),
            LibraryMode::Albums => (3, state.lib_cursors[2].selected),
        },
        Pane::Tracks => match &state.view {
            View::Artist(page) => (4, page.selected),
            View::Tracks => (5, state.track_cursor().selected),
            View::Settings(page) => (6, page.selected),
        },
    }
}

/// Each move pushes `page_due` out; `Tick` asks for the page once it passes,
/// so fast scrolling costs nothing until it slows.
pub(super) fn rest_then_page(state: &mut AppState, before: (u8, usize)) -> Vec<Effect> {
    let now = cursor(state);
    // A key at the end asks for more too. Pages never load on their own.
    if now != before || state.page_due.is_none_or(|(_, list)| list != now.0) {
        state.page_due = Some((Instant::now() + PAGE_IDLE, now.0));
    }
    vec![]
}

pub(super) fn page_in(state: &mut AppState) -> Vec<Effect> {
    if let Overlay::Search { selected, query, category } = &state.overlay {
        let Search { results, total, fetched, loading_more } = &mut state.store.search;
        let Loadable::Loaded(res) = results else { return vec![] };
        if *fetched < *total && !*loading_more && *selected + SEARCH_MARGIN >= res.len() {
            *loading_more = true;
            return vec![Effect::Search { query: search_terms(query), cat: *category, offset: *fetched }];
        }
        return vec![];
    }
    let f = &state.lib_filters[state.lib_mode.index()];
    match state.focus {
        Pane::Library => match state.lib_mode {
            LibraryMode::Playlists => {
                if state.playlists().wants_more_matching(f, LOAD_MARGIN) {
                    let list = &mut state.store.playlists;
                    list.loading = true;
                    return vec![Effect::FetchPlaylists { offset: list.items.len() as u32 }];
                }
            }
            LibraryMode::Artists => {
                if state.artists().wants_more_matching(f, LOAD_MARGIN) {
                    let list = &mut state.store.artists;
                    list.loading = true;
                    return vec![Effect::FetchArtists { after: list.items.last().map(|a| a.uri.clone()) }];
                }
            }
            LibraryMode::Albums => {
                if state.albums().wants_more_matching(f, LOAD_MARGIN) {
                    let list = &mut state.store.albums;
                    list.loading = true;
                    return vec![Effect::FetchAlbums { offset: list.items.len() as u32 }];
                }
            }
        },
        Pane::Tracks => match state.view {
            View::Artist(_) => return more_releases(state),
            View::Tracks if state.rows().wants_more_matching(&state.tracks_filter, LOAD_MARGIN) => {
                return request_more_tracks(state);
            }
            View::Tracks | View::Settings(_) => {}
        },
    }
    vec![]
}
