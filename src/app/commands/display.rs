//! Settings rows and the `:view` `:col` `:sort` commands.

use crate::app::app::fail;
use crate::app::commands::{perform, Intent};
use crate::app::nav::filter::{Sort, SortBy};
use crate::app::nav::sort::{sort_releases, sort_songs, sortable};
use crate::app::nav::Screen;
use crate::app::settings::{Row, ViewMode};
use crate::app::{App, Effect};

/// ←/→ on a settings row. Shuffle and repeat go the same way as their keys.
pub(in crate::app) fn change_setting(state: &mut App, row: Row, delta: i32) -> Vec<Effect> {
    match row {
        Row::Shuffle => return perform(state, Intent::ToggleShuffle),
        Row::Repeat => {
            // Three modes in a ring: one back is two on.
            for _ in 0..delta.rem_euclid(3) {
                perform(state, Intent::CycleRepeat);
            }
        }
        Row::LibraryWidth => state.resize_library(2 * delta),
        Row::TrackView => {
            state.settings.track_view =
                if state.settings.track_view == ViewMode::List { ViewMode::Compact } else { ViewMode::List };
        }
        Row::ArtistView => {
            state.settings.artist_view =
                if state.settings.artist_view == ViewMode::Grid { ViewMode::List } else { ViewMode::Grid };
        }
        Row::AlbumColumn => state.settings.album_column = !state.settings.album_column,
        Row::TimeColumn => state.settings.time_column = !state.settings.time_column,
        Row::CoverEra => state.settings.cover_era = state.settings.cover_era.step(delta),
    }
    vec![]
}

/// `:view:list` / `:view:compact` on a track list, `:view:grid` / `:view:list`
/// on an artist page.
pub(in crate::app) fn set_view(state: &mut App, view: ViewMode) -> Vec<Effect> {
    match (&state.nav.screen, view) {
        (Screen::Tracks(_), ViewMode::List | ViewMode::Compact) => state.settings.track_view = view,
        (Screen::Artist(_), ViewMode::List | ViewMode::Grid) => state.settings.artist_view = view,
        (_, ViewMode::Grid) => return fail(state, ":view:grid is only available on an artist page."),
        (_, ViewMode::Compact) => return fail(state, ":view:compact is only available inside a playlist or album."),
        (Screen::Settings { .. }, ViewMode::List) => return fail(state, "The settings have no list view."),
    }
    vec![]
}

/// `:col:album` / `:col:time`: hide that column of the track list, or show it.
pub(in crate::app) fn toggle_column(state: &mut App, row: Row) -> Vec<Effect> {
    if !matches!(state.nav.screen, Screen::Tracks(_)) {
        return fail(state, ":col is only available inside a playlist or album.");
    }
    change_setting(state, row, 1)
}

/// `:sort:title|album|artist|time` on a track list, `:sort:title|year` on an
/// artist page. `:asc` or `:desc` sets the direction; without, the same column
/// again turns it around. `:sort` alone gives the usual order back. The cursor
/// goes to the top. What's only partly here is read to its end first, and shows
/// sorted once it is.
pub(in crate::app) fn sort_view(state: &mut App, words: Option<(SortBy, Option<bool>)>) -> Vec<Effect> {
    let now = match &state.nav.screen {
        Screen::Artist(page) => page.sort,
        Screen::Tracks(_) => state.track_cursor().sort,
        Screen::Settings { .. } => None,
    };
    let sort = words.map(|(by, desc)| Sort::toward(by, desc, now));
    let by = sort.map(|s| s.by);
    match state.nav.screen {
        Screen::Artist(_) if matches!(by, Some(SortBy::Album | SortBy::Artist | SortBy::Time)) => {
            fail(state, "An artist page sorts by title or year.")
        }
        Screen::Artist(_) => sort_releases(state, sort),
        Screen::Tracks(_) if by == Some(SortBy::Year) => fail(state, ":sort:year is only available on an artist page."),
        Screen::Tracks(_) if sortable(state) => sort_songs(state, sort),
        Screen::Tracks(_) | Screen::Settings { .. } => {
            fail(state, ":sort is only available inside a playlist, an album, Liked Songs or an artist page.")
        }
    }
}
