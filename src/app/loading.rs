//! What the screen and the player need read next: `sync` is told where the
//! cursor is and what shows, and asks for it.

use crate::app::app::{set_notice, WebLogin};
use crate::app::filter::shows;
use crate::app::model::{LibraryMode, Loadable, Uri};
use crate::app::nav::{Overlay, Pane, Screen};
use crate::app::open::cursor;
use crate::app::ports::LengthPage;
use crate::app::search::SEARCH_MARGIN;
use crate::app::sync::{self, near_cursor, COVER_WANTED, LOAD_MARGIN, RELEASE_MARGIN};
use crate::app::{App, Effect};
use std::time::Instant;

pub(in crate::app) fn rest_then_page(state: &mut App, before: (u8, usize)) -> Vec<Effect> {
    let now = cursor(state);
    state.sync.rest_then_page(before, now);
    vec![]
}

/// The resting cursor's page, unless the keys have moved to another list since.
pub(in crate::app) fn page_due(state: &mut App) -> Vec<Effect> {
    match state.sync.page_due.take_if(|(due, _)| Instant::now() >= *due) {
        Some((_, list)) if list == cursor(state).0 => page_in(state),
        _ => vec![],
    }
}

fn page_in(state: &mut App) -> Vec<Effect> {
    if let Overlay::Search { selected, ref query, category } = state.nav.overlay {
        let search = &state.store.search;
        let Loadable::Loaded(res) = &search.results else { return vec![] };
        if search.fetched < search.total && !search.loading_more && selected + SEARCH_MARGIN >= res.len() {
            return sync::search_page(&mut state.store, query, category);
        }
        return vec![];
    }
    let f = &state.nav.lib_filters[state.nav.lib_mode.index()];
    match state.nav.focus {
        Pane::Library => match state.nav.lib_mode {
            LibraryMode::Playlists => {
                if state.playlists().wants_more_matching(f, LOAD_MARGIN) {
                    return sync::next_playlists(&mut state.store);
                }
            }
            LibraryMode::Artists => {
                if state.artists().wants_more_matching(f, LOAD_MARGIN) {
                    return sync::next_artists(&mut state.store);
                }
            }
            LibraryMode::Albums => {
                if state.albums().wants_more_matching(f, LOAD_MARGIN) {
                    return sync::next_albums(&mut state.store);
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
    sync::more_tracks(&mut state.store, context)
}

/// The list on screen, after its first page failed.
pub(in crate::app) fn reload_list(state: &mut App) -> Vec<Effect> {
    let Some(uri) = state.nav.list().map(Uri::from) else { return vec![] };
    if let Some(list) = state.songs_mut() {
        list.loading = true;
    }
    sync::first_page(uri)
}

/// A changed list is read again; the songs here stay up until it's in.
pub(in crate::app) fn start_update(state: &mut App, uri: Uri) -> Vec<Effect> {
    sync::queue_update(&mut state.sync, uri);
    set_notice(state, "\u{21bb}", "There are new changes. Updating in the background.".into());
    sync::next_update(&mut state.sync, state.changing)
}

fn wants_more_releases(state: &App) -> bool {
    let margin = RELEASE_MARGIN.max(state.nav.artist_cols as usize);
    let Screen::Artist(page) = &state.nav.screen else { return false };
    let page = page.with(state.store.discography(&page.uri));
    // Name-filtered, more is read only from the last match.
    let margin = if page.name_filter.is_empty() { margin } else { 1 };
    page.shown().is_some_and(|list| !list.loading)
        && !page.fully_loaded()
        && page.selected + margin >= page.choices().len()
}

fn next_releases(state: &mut App) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    sync::next_releases(&mut state.store, &page.uri, page.filter)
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

pub(in crate::app) fn load_releases(state: &mut App) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    sync::load_releases(&mut state.store, &page.uri, page.filter)
}

/// The missing covers of the artist page on screen, nearest the cursor first.
/// One batch at a time.
pub(in crate::app) fn next_covers(state: &mut App) -> Vec<Effect> {
    if !state.sync.covers_idle() {
        return vec![];
    }
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let page = page.with(state.store.discography(&page.uri));
    let Some(list) = page.shown() else { return vec![] };
    let cards = page.choices();
    let mut near: Vec<usize> = (0..cards.len()).collect();
    near.sort_by_key(|&i| i.abs_diff(page.selected));
    let urls = near.into_iter().take(COVER_WANTED).filter_map(|i| list.items[cards[i]].cover_url.as_deref());
    sync::next_covers(&mut state.sync, &state.store, urls)
}

/// Start the next background job unless one is running: the row nearest the
/// cursor, in the library list on screen, whose extra info isn't cached or
/// has gone stale.
pub(in crate::app) fn next_background(state: &mut App) -> Vec<Effect> {
    // Release counts cost two calls per artist on `/artists/{id}/albums`, the
    // endpoint Spotify blocks first. They come only from an opened artist page's
    // release list, so only playlists have a job.
    if !state.sync.background_free()
        || state.web_login != WebLogin::Good
        || state.nav.lib_mode != LibraryMode::Playlists
    {
        return vec![];
    }
    let f = state.nav.lib_filter();
    let uri = near_cursor(state.playlists())
        .find(|p| shows(*p, f) && !state.store.playlist_lengths.is_fresh(&p.uri))
        .map(|p| p.uri.clone());
    match uri {
        Some(uri) => sync::start_length(&mut state.sync, uri),
        None => vec![],
    }
}

pub(in crate::app) fn playlist_length_page(
    state: &mut App,
    uri: Uri,
    offset: u32,
    page: Option<LengthPage>,
) -> Vec<Effect> {
    let logged_in = state.web_login == WebLogin::Good;
    let (mut fx, done) = sync::playlist_length_page(&mut state.sync, &mut state.store, logged_in, uri, offset, page);
    if done {
        fx.extend(next_background(state));
    }
    fx
}
