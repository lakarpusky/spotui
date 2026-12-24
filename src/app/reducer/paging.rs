//! Moving the cursor, and reading more once it rests.

use super::*;

pub(super) fn move_selection(state: &mut AppState, delta: i32) -> Vec<Effect> {
    let before = cursor(state);
    if let Overlay::Search { results: Loadable::Loaded(res), selected, total, fetched, .. } = &mut state.overlay {
        *selected = step(*selected, res.len(), delta, fetched >= total);
    } else if searching(state) {
        return vec![];
    } else {
        match state.focus {
            Pane::Library => {
                let f = &state.lib_filters[state.lib_mode.index()];
                match state.lib_mode {
                    LibraryMode::Playlists => state.playlists.move_matching(f, delta),
                    LibraryMode::Artists => state.artists.move_matching(f, delta),
                    LibraryMode::Albums => state.albums.move_matching(f, delta),
                }
                state.pending.library_row = None; // the user is choosing now
            }
            Pane::Tracks => match &mut state.view {
                View::Artist(page) => page.move_rows(delta, state.artist_cols as usize, page.fully_loaded()),
                View::Tracks => {
                    if !state.tracks.items.is_empty() {
                        state.go_to_song = None; // the user is choosing now
                        state.pending.song = None;
                    }
                    state.tracks.move_matching(&state.tracks_filter, delta);
                }
                View::Settings(page) => page.selected = step(page.selected, Row::ALL.len(), delta, true),
            },
        }
    }
    rest_then_page(state, before)
}

/// The search is open: its keys never reach the list hidden behind it.
pub(super) fn searching(state: &AppState) -> bool {
    matches!(state.overlay, Overlay::Search { .. })
}

/// Which list the keys move, and where it is.
pub(super) fn cursor(state: &AppState) -> (u8, usize) {
    if let Overlay::Search { results: Loadable::Loaded(_), selected, .. } = &state.overlay {
        return (0, *selected);
    }
    match state.focus {
        Pane::Library => match state.lib_mode {
            LibraryMode::Playlists => (1, state.playlists.selected),
            LibraryMode::Artists => (2, state.artists.selected),
            LibraryMode::Albums => (3, state.albums.selected),
        },
        Pane::Tracks => match &state.view {
            View::Artist(page) => (4, page.selected),
            View::Tracks => (5, state.tracks.selected),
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

/// The next page of the list the keys move, when near its loaded end.
pub(super) fn page_in(state: &mut AppState) -> Vec<Effect> {
    if let Overlay::Search { results: Loadable::Loaded(res), selected, total, fetched, loading_more, query, category } =
        &mut state.overlay
    {
        if *fetched < *total && !*loading_more && *selected + SEARCH_MARGIN >= res.len() {
            *loading_more = true;
            return vec![Effect::Search { query: search_terms(query), cat: *category, offset: *fetched }];
        }
        return vec![];
    }
    if searching(state) {
        return vec![];
    }
    let f = &state.lib_filters[state.lib_mode.index()];
    match state.focus {
        Pane::Library => match state.lib_mode {
            LibraryMode::Playlists => {
                let list = &mut state.playlists;
                if list.wants_more_matching(f, LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchPlaylists { offset: list.items.len() as u32 }];
                }
            }
            LibraryMode::Artists => {
                let list = &mut state.artists;
                if list.wants_more_matching(f, LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchArtists { after: list.items.last().map(|a| a.uri.clone()) }];
                }
            }
            LibraryMode::Albums => {
                let list = &mut state.albums;
                if list.wants_more_matching(f, LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchAlbums { offset: list.items.len() as u32 }];
                }
            }
        },
        Pane::Tracks => match state.view {
            View::Artist(_) => return more_releases(state),
            View::Tracks if state.tracks.wants_more_matching(&state.tracks_filter, LOAD_MARGIN) => {
                return request_more_tracks(state);
            }
            View::Tracks | View::Settings(_) => {}
        },
    }
    vec![]
}
