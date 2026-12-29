//! `:sort`: the order on screen, reading on first when it needs the whole list.

use crate::app::app::set_notice;
use crate::app::nav::filter::Sort;
use crate::app::nav::Screen;
use crate::app::sync::{read_to_sort, request_more_tracks};
use crate::app::{model, App, Effect};

/// A playlist, an album or Liked Songs; not search results.
pub(in crate::app) fn sortable(state: &App) -> bool {
    state
        .nav
        .list()
        .is_some_and(|c| c == model::LIKED_URI || c.starts_with("spotify:playlist:") || c.starts_with("spotify:album:"))
}

/// 1 call per 50 songs not on disk.
pub(in crate::app) fn sort_songs(state: &mut App, sort: Option<Sort>) -> Vec<Effect> {
    if state.track_cursor().sort == sort {
        return vec![];
    }
    state.sort_songs_by(sort);
    to_top(state);
    if sort.is_some() && (state.songs().has_more() || state.songs().loading) {
        set_notice(state, "\u{21bb}", "Reading the rest of the list to sort it.".into());
        return request_more_tracks(state);
    }
    vec![]
}

pub(in crate::app) fn to_top(state: &mut App) {
    let first = state.rows().matching(state.nav.list_filter()).first().copied();
    state.select_song(first.unwrap_or(0));
}

/// 1 call per 10 releases still missing of what the type filter shows.
pub(in crate::app) fn sort_releases(state: &mut App, sort: Option<Sort>) -> Vec<Effect> {
    let Screen::Artist(page) = &mut state.nav.screen else { return vec![] };
    if page.sort == sort {
        return vec![];
    }
    page.sort = sort;
    page.selected = 0;
    if sort.is_some() && !page.with(state.store.discography(&page.uri)).fully_loaded() {
        set_notice(state, "\u{21bb}", "Reading the rest of the releases to sort them.".into());
        return read_to_sort(state);
    }
    vec![]
}
