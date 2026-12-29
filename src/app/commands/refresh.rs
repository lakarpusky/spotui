use crate::app::app::fail;
use crate::app::commands::changes::STILL_CHANGING;
use crate::app::commands::{perform, Intent};
use crate::app::model::Uri;
use crate::app::nav::{LibraryMode, Pane, Screen};
use crate::app::sync::{ask_recheck, load_releases, reload_list, updating};
use crate::app::{model, App, Effect};
use std::time::{Duration, Instant};

/// Between two `:refresh`.
pub(in crate::app) const REFRESH_EVERY: Duration = Duration::from_secs(30);

/// `:refresh`: ask again for what the active panel couldn't load, or whether
/// the playlists or songs it shows changed in another app.
pub(in crate::app) fn refresh_command(state: &mut App) -> Vec<Effect> {
    let (loading, failed) = match (state.nav.focus, &state.nav.screen) {
        (Pane::Library, _) => match state.nav.lib_mode {
            LibraryMode::Playlists => (state.store.playlists.loading, state.store.playlists.failed),
            LibraryMode::Artists => (state.store.artists.loading, state.store.artists.failed),
            LibraryMode::Albums => (state.store.albums.loading, state.store.albums.failed),
        },
        (Pane::Tracks, Screen::Tracks(_)) => (state.songs().loading, state.songs().failed),
        (Pane::Tracks, Screen::Artist(page)) => {
            let page = page.with(state.store.discography(&page.uri));
            (page.shown().is_some_and(|list| list.loading), !page.shown_read())
        }
        (Pane::Tracks, Screen::Settings { .. }) => (false, false),
    };
    // A list of the user's own may have changed in another app.
    let songs = state.nav.list().map(Uri::from).filter(|_| state.nav.focus == Pane::Tracks);
    let recheck = match (&songs, &state.nav.screen) {
        (None, _) => state.nav.focus == Pane::Library && state.nav.lib_mode == LibraryMode::Playlists,
        (Some(uri), Screen::Tracks(_)) => uri == model::LIKED_URI || uri.starts_with("spotify:playlist:"),
        _ => false,
    };
    if loading || songs.as_ref().is_some_and(|uri| updating(state, uri)) || state.sync.recheck.is_some() {
        return fail(state, "It's still loading.");
    }
    if !failed && recheck && state.changing {
        return fail(state, STILL_CHANGING);
    }
    if !failed && !recheck {
        return fail(state, "This panel loaded fine, so there's nothing to refresh.");
    }
    if let Some(left) = state.sync.refreshed_at.and_then(|at| REFRESH_EVERY.checked_sub(at.elapsed())) {
        return fail(state, &format!("You can refresh again in {}s.", left.as_secs() + 1));
    }
    state.sync.refreshed_at = Some(Instant::now());
    if !failed {
        return ask_recheck(state, songs);
    }
    match (state.nav.focus, &state.nav.screen) {
        // Switching to a list that failed asks for it again.
        (Pane::Library, _) => perform(state, Intent::SetLibraryMode(state.nav.lib_mode)),
        (Pane::Tracks, Screen::Artist(_)) => load_releases(state),
        (Pane::Tracks, Screen::Tracks(_)) => reload_list(state),
        (Pane::Tracks, Screen::Settings { .. }) => vec![],
    }
}
