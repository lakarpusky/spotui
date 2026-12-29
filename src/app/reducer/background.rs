//! The background lane: playlist lengths.

use crate::app::model::Uri;
use crate::app::nav::filter::shows;
use crate::app::nav::LibraryMode;
use crate::app::ports::{LengthPage, LENGTH_MAX_TRACKS};
use crate::app::reducer::BACKGROUND_WINDOW;
use crate::app::state::{Background, WebLogin};
use crate::app::store::Rows;
use crate::app::{AppState, Effect};
use std::time::Duration;

/// Start the next background job unless one is running: the row nearest the
/// cursor, in the library list on screen, whose extra info isn't cached or
/// has gone stale.
pub(in crate::app) fn next_background(state: &mut AppState) -> Vec<Effect> {
    if state.background.is_some() || !state.updates.is_empty() || state.web_login != WebLogin::Good {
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
    state.background = Some(job);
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
    state: &mut AppState,
    uri: Uri,
    offset: u32,
    page: Option<LengthPage>,
) -> Vec<Effect> {
    let Some(Background::PlaylistLength { uri: job, offset: at, sum }) = &mut state.background else {
        return vec![];
    };
    if *job != uri || *at != offset {
        return vec![];
    }
    let length = match page {
        // Refused login: nothing was learned, so ask again once logged in.
        None if state.web_login != WebLogin::Good => {
            state.background = None;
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
    state.background = None;
    next_background(state)
}
