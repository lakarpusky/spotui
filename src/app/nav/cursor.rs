//! Moving the cursor, and reading more once it rests.

use crate::app::model::Loadable;
use crate::app::nav::{LibraryMode, Overlay, Pane, Screen};
use crate::app::settings::Row;
use crate::app::store::step;
use crate::app::sync::rest_then_page;
use crate::app::{AppState, Effect};

pub(in crate::app) fn move_selection(state: &mut AppState, delta: i32) -> Vec<Effect> {
    let before = cursor(state);
    if let Overlay::Search { selected, .. } = &mut state.nav.overlay {
        let search = &state.store.search;
        let Loadable::Loaded(res) = &search.results else { return vec![] };
        *selected = step(*selected, res.len(), delta, search.fetched >= search.total);
    } else {
        match state.nav.focus {
            Pane::Library => {
                move_library(state, delta);
                state.pending.library_row = None; // the user is choosing now
            }
            Pane::Tracks => match &mut state.nav.screen {
                Screen::Artist(page) => {
                    page.move_rows(state.store.discography(&page.uri), delta, state.nav.artist_cols as usize)
                }
                Screen::Tracks(_) => {
                    if !state.songs().items.is_empty() {
                        state.nav.set_finding(None); // the user is choosing now
                        state.pending.song = None;
                    }
                    let to = state.rows().moved(state.nav.list_filter(), delta);
                    state.select_song(to);
                }
                Screen::Settings { selected, .. } => *selected = step(*selected, Row::ALL.len(), delta, true),
            },
        }
    }
    rest_then_page(state, before)
}

/// The library list on screen's cursor, moved among what its filter shows.
pub(in crate::app) fn move_library(state: &mut AppState, delta: i32) {
    let f = state.nav.lib_filter();
    let to = match state.nav.lib_mode {
        LibraryMode::Playlists => state.playlists().moved(f, delta),
        LibraryMode::Artists => state.artists().moved(f, delta),
        LibraryMode::Albums => state.albums().moved(f, delta),
    };
    state.nav.lib_cursors[state.nav.lib_mode.index()].selected = to;
}

/// The search is open: its keys never reach the list hidden behind it.
pub(in crate::app) fn searching(state: &AppState) -> bool {
    matches!(state.nav.overlay, Overlay::Search { .. })
}

/// Which list the keys move, and where it is.
pub(in crate::app) fn cursor(state: &AppState) -> (u8, usize) {
    if let (Overlay::Search { selected, .. }, Loadable::Loaded(_)) = (&state.nav.overlay, &state.store.search.results) {
        return (0, *selected);
    }
    match state.nav.focus {
        Pane::Library => match state.nav.lib_mode {
            LibraryMode::Playlists => (1, state.nav.lib_cursors[0].selected),
            LibraryMode::Artists => (2, state.nav.lib_cursors[1].selected),
            LibraryMode::Albums => (3, state.nav.lib_cursors[2].selected),
        },
        Pane::Tracks => match &state.nav.screen {
            Screen::Artist(page) => (4, page.selected),
            Screen::Tracks(_) => (5, state.track_cursor().selected),
            Screen::Settings { selected, .. } => (6, *selected),
        },
    }
}
