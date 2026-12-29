//! Opening, going back and leaving: the screen and the way back.

use crate::app::model::{Loadable, SearchResults, Track, Uri};
use crate::app::nav::cursor::searching;
use crate::app::nav::{filter, ArtistPage, LibraryMode, Overlay, Pane, Screen, TrackScreen, Under};
use crate::app::player::transport::{play_album, play_from_view, unavailable};
use crate::app::reducer::edits::picked_song;
use crate::app::reducer::lists::{check_saved, drop_cut_sort, request_more_tracks, updating};
use crate::app::reducer::search::{search_terms, send_search};
use crate::app::reducer::{apply_action, fail, ARTIST_PAGES_CAP, RELEASE_MARGIN};
use crate::app::settings::{Row, ViewMode};
use crate::app::store::{Cursor, Discography, Listing};
use crate::app::{Action, AppState, Effect};

pub(in crate::app) fn activate(state: &mut AppState) -> Vec<Effect> {
    // Enter on an edited query that hasn't gone out yet, or one that failed, sends it now.
    if searching(state) && matches!(state.store.search.results, Loadable::NotLoaded | Loadable::Failed) {
        return send_search(state);
    }
    // Search overlay has priority when open.
    if let (Overlay::Search { selected, query, .. }, Loadable::Loaded(res)) =
        (&state.nav.overlay, &state.store.search.results)
    {
        let selected = *selected;
        match res {
            SearchResults::Tracks(tracks) => {
                if let Some(t) = tracks.get(selected).cloned() {
                    if !t.playable {
                        return fail(state, &unavailable(&t));
                    }
                    let tracks = tracks.clone();
                    let query = search_terms(query);
                    park_view(state);
                    state.search_query = Some(query);
                    state.nav.back.clear();
                    let total = tracks.len() as u32;
                    state.store.put("spotui:search", Listing::of(tracks, total));
                    state.nav.cursors.insert("spotui:search".into(), Cursor { selected, sort: None });
                    state.nav.show_list("spotui:search".into());
                    state.nav.overlay = Overlay::None;
                    state.nav.focus = Pane::Tracks;
                    return play_from_view(state, "spotui:search".into());
                }
            }
            SearchResults::Artists(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    // Opened before the overlay closes: the page takes its name from the result.
                    let fx = open_root(state, uri);
                    state.nav.overlay = Overlay::None;
                    return fx;
                }
            }
            SearchResults::Albums(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    state.nav.overlay = Overlay::None;
                    return open_root(state, uri);
                }
            }
        }
    }
    if searching(state) {
        return vec![];
    }

    match state.nav.focus {
        Pane::Tracks => {
            match state.nav.screen {
                Screen::Artist(_) => return activate_artist_row(state),
                Screen::Settings { .. } => return vec![],
                Screen::Tracks(_) => {}
            }
            if let (Some(ctx), Some(t)) =
                (state.nav.list().map(str::to_string), state.rows().picked(state.nav.list_filter()).cloned())
            {
                // The song playing goes on: trying would stop it for nothing.
                if !t.playable {
                    return fail(state, &unavailable(&t));
                }
                return play_from_view(state, ctx);
            }
        }
        Pane::Library => {
            let f = state.nav.lib_filter();
            let uri = match state.nav.lib_mode {
                LibraryMode::Playlists => state.playlists().picked(f).map(|p| p.uri.clone()),
                LibraryMode::Artists => state.artists().picked(f).map(|a| a.uri.clone()),
                LibraryMode::Albums => state.albums().picked(f).map(|a| a.uri.clone()),
            };
            if let Some(uri) = uri {
                return open_root(state, uri);
            }
        }
    }
    vec![]
}

/// Open something from the library or search. It starts a fresh trail, so
/// Esc has no artist page to go back to.
pub(in crate::app) fn open_root(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    state.nav.back.clear();
    // What was opened gets the keys, so the user can move in it at once.
    state.nav.focus = Pane::Tracks;
    if uri.starts_with("spotify:artist:") {
        open_artist(state, uri, false)
    } else {
        open_list(state, uri)
    }
}

pub(in crate::app) fn open_list(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    park_view(state);
    open_context(state, uri)
}

/// Esc to a list `:go` left: as it was, however long ago, so the cursor is on
/// the same song at no cost.
pub(in crate::app) fn back_to_list(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    if state.store.held(&uri).is_none() {
        return open_list(state, uri);
    }
    park_view(state);
    drop_cut_sort(state, &uri);
    state.store.show(&uri);
    let check = check_saved(state, &uri);
    state.nav.show_list(uri);
    check.into_iter().collect()
}

/// `:go:artist` / `:go:album`: the page of the song under the cursor. Esc
/// comes back to it.
pub(in crate::app) fn go_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let Some(to @ ("artist" | "album")) = line.strip_prefix("go:") else {
        return fail(state, "Usage: :go:artist or :go:album");
    };
    let (Some(track), Some(from)) = (picked_song(state), state.nav.list().map(str::to_string)) else {
        return fail(state, "Put the cursor on a song first.");
    };
    let page = if to == "artist" { track.artist_uri } else { track.album_uri };
    let Some(page) = page else {
        return fail(state, &format!("“{}” has no {to} page on Spotify.", track.title));
    };
    if page == from {
        return fail(state, &format!("You're already on “{}”.", track.album));
    }
    state.nav.back.push(from);
    if to == "artist" {
        return open_artist(state, page, false);
    }
    let mut fx = open_list(state, page.clone());
    state.nav.set_finding(Some(track.uri));
    fx.extend(find_song(state));
    fx
}

/// Cursor on the song `:go:album` came from, reading a long album on until
/// it's in.
pub(in crate::app) fn find_song(state: &mut AppState) -> Vec<Effect> {
    let Some(song) = state.nav.finding() else { return vec![] };
    if state.songs().loading {
        return vec![];
    }
    if let Some(i) = state.songs().items.iter().position(|t| t.uri == song) {
        state.select_song(i);
        state.nav.set_finding(None);
        return vec![];
    }
    let more = request_more_tracks(state);
    if more.is_empty() {
        state.nav.set_finding(None);
    }
    more
}

/// From memory when fresh, else one call. The name comes from the row opened.
/// `keep_filter` on Esc back from a release; opened anew, the filter resets.
pub(in crate::app) fn open_artist(state: &mut AppState, uri: Uri, keep_filter: bool) -> Vec<Effect> {
    let name = artist_name(state, &uri);
    park_view(state);
    let mut page = state.nav.pages.remove(&uri).unwrap_or_else(|| ArtistPage::new(uri.clone(), name));
    if !keep_filter {
        filter::reset(&mut page);
        state.pending.artists.remove(&uri);
    }
    // No track list behind the page, so keys that act on a track find none.
    state.nav.screen = Screen::Artist(page);
    clamp_artist_cursor(state);
    state.cover_asks.retain(|_, failed| !*failed);
    let mut fx = load_releases(state);
    fx.extend(check_saved(state, &uri));
    fx
}

pub(in crate::app) fn wants_more_releases(state: &AppState) -> bool {
    let margin = RELEASE_MARGIN.max(state.nav.artist_cols as usize);
    let Screen::Artist(page) = &state.nav.screen else { return false };
    let page = page.with(state.store.discography(&page.uri));
    // Name-filtered, more is read only from the last match.
    let margin = if page.name_filter.is_empty() { margin } else { 1 };
    page.shown().is_some_and(|list| !list.loading)
        && !page.fully_loaded()
        && page.selected + margin >= page.choices().len()
}

pub(in crate::app) fn more_releases(state: &mut AppState) -> Vec<Effect> {
    if !wants_more_releases(state) {
        return vec![];
    }
    next_releases(state)
}

/// A sort needs every release the filters leave room for: the next page of them,
/// one at a time.
pub(in crate::app) fn read_to_sort(state: &mut AppState) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let page = page.with(state.store.discography(&page.uri));
    if page.sort.is_none() || page.fully_loaded() || page.shown().is_none_or(|list| list.loading) {
        return vec![];
    }
    next_releases(state)
}

pub(in crate::app) fn next_releases(state: &mut AppState) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let data = state.store.releases.entry(page.uri.clone()).or_default();
    // Read on from the filter's own group, so its exact total comes with this call.
    if data.source(page.filter).is_none() {
        if let Some(kind) = page.filter.group() {
            data.seed_group(kind);
        }
    }
    let (uri, group) = (page.uri.clone(), data.source(page.filter));
    let list = data.shown_mut(page.filter);
    list.loading = true;
    vec![Effect::FetchReleases { uri, group, offset: list.items.len() as u32 }]
}

/// The name on the row the artist was opened from: the library list, a search
/// result (the overlay is still open while the page opens), or a song.
pub(in crate::app) fn artist_name(state: &AppState, uri: &str) -> String {
    if let Some(a) = state.store.artists.items.iter().find(|a| a.uri == uri) {
        return a.name.clone();
    }
    match &state.store.search.results {
        Loadable::Loaded(SearchResults::Artists(items)) if searching(state) => {
            items.iter().find(|a| a.uri == uri).map(|a| a.name.clone()).unwrap_or_default()
        }
        _ => {
            let song = state.songs().items.iter().find(|t| t.artist_uri.as_deref() == Some(uri));
            song.and_then(|t| t.artists.first().cloned()).unwrap_or_default()
        }
    }
}

/// The shown list's first page, if missing or past its TTL: one call.
pub(in crate::app) fn load_releases(state: &mut AppState) -> Vec<Effect> {
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let data = state.store.releases.entry(page.uri.clone()).or_default();
    let filter = page.filter;
    if !data.stale(filter) || data.shown(filter).is_some_and(|list| list.loading) {
        return vec![];
    }
    // Wait for the first page on its way: it may hold every release.
    if data.source(filter).is_some() && data.fetched_at().is_none() && data.releases.loading {
        return vec![];
    }
    let (uri, group) = (page.uri.clone(), data.source(filter));
    data.shown_mut(filter).loading = true;
    vec![Effect::FetchReleases { uri, group, offset: 0 }]
}

/// `:settings`: over what's in the main panel, which Esc comes back to.
pub(in crate::app) fn open_settings(state: &mut AppState) -> Vec<Effect> {
    state.nav.focus = Pane::Tracks;
    let artist = match &state.nav.screen {
        Screen::Settings { .. } => return vec![],
        Screen::Artist(page) => Some(page.uri.clone()),
        Screen::Tracks(_) => None,
    };
    let under = match artist {
        Some(uri) => {
            park_view(state);
            Under::Artist(uri)
        }
        None => match std::mem::take(&mut state.nav.screen) {
            Screen::Tracks(list) => Under::List(list),
            _ => Under::List(TrackScreen::default()),
        },
    };
    state.nav.screen = Screen::Settings { selected: 0, under };
    vec![]
}

pub(in crate::app) fn close_settings(state: &mut AppState) -> Vec<Effect> {
    match std::mem::take(&mut state.nav.screen) {
        Screen::Settings { under: Under::Artist(uri), .. } => open_artist(state, uri, true),
        Screen::Settings { under: Under::List(list), .. } => {
            state.nav.screen = Screen::Tracks(list);
            vec![]
        }
        other => {
            state.nav.screen = other;
            vec![]
        }
    }
}

/// ←/→ on a settings row. Shuffle and repeat go the same way as their keys.
pub(in crate::app) fn change_setting(state: &mut AppState, row: Row, delta: i32) -> Vec<Effect> {
    match row {
        Row::Shuffle => return apply_action(state, Action::ToggleShuffle),
        Row::Repeat => {
            // Three modes in a ring: one back is two on.
            for _ in 0..delta.rem_euclid(3) {
                apply_action(state, Action::CycleRepeat);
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

/// Leave the current screen. An artist page goes back into the cache.
pub(in crate::app) fn park_view(state: &mut AppState) {
    let mut page = match std::mem::take(&mut state.nav.screen) {
        Screen::Artist(page) => page,
        Screen::Settings { under, .. } => {
            if let Under::List(list) = under {
                state.nav.screen = Screen::Tracks(list);
            }
            return;
        }
        list @ Screen::Tracks(_) => {
            state.nav.screen = list;
            return;
        }
    };
    // A sort cut short by leaving is dropped, not taken up again unasked.
    if page.sort.is_some() && !page.with(state.store.discography(&page.uri)).fully_loaded() {
        page.sort = None;
    }
    if state.nav.pages.len() >= ARTIST_PAGES_CAP && !state.nav.pages.contains_key(&page.uri) {
        // Never a page Esc or `g` leads back to.
        let kept = |u: &Uri| state.nav.back.contains(u) || state.player.back.contains(u);
        let oldest = state
            .nav
            .pages
            .iter()
            .filter(|(u, _)| !kept(u))
            .min_by_key(|(u, _)| state.store.discography(u).fetched_at())
            .map(|(u, _)| u.clone());
        if let Some(uri) = oldest {
            state.nav.pages.remove(&uri);
            state.store.releases.remove(&uri);
        }
    }
    state.nav.pages.insert(page.uri.clone(), page);
}

/// The page of `uri`, on screen or left, with its releases.
pub(in crate::app) fn artist_page_mut<'a>(
    state: &'a mut AppState,
    uri: &str,
) -> Option<(&'a mut ArtistPage, &'a mut Discography)> {
    let page = match &mut state.nav.screen {
        Screen::Artist(page) if page.uri == uri => page,
        _ => state.nav.pages.get_mut(uri)?,
    };
    Some((page, state.store.releases.entry(uri.to_string()).or_default()))
}

pub(in crate::app) fn clamp_artist_cursor(state: &mut AppState) {
    if let Screen::Artist(page) = &mut state.nav.screen {
        let n = page.with(state.store.discography(&page.uri)).choices().len();
        page.selected = page.selected.min(n.saturating_sub(1));
    }
}

pub(in crate::app) fn selected_release(state: &AppState) -> Option<(Uri, Uri, u32)> {
    let Screen::Artist(page) = &state.nav.screen else { return None };
    let page = page.with(state.store.discography(&page.uri));
    let r = page.shown()?.items.get(*page.choices().get(page.selected)?)?;
    Some((page.uri.clone(), r.uri.clone(), r.track_count))
}

/// Enter: open the release (Esc comes back).
pub(in crate::app) fn activate_artist_row(state: &mut AppState) -> Vec<Effect> {
    let Some((artist, uri, _)) = selected_release(state) else { return vec![] };
    state.nav.back.push(artist);
    open_list(state, uri)
}

/// Ctrl+Enter: play the release in place, from the track cache or one call.
/// A newer pick replaces one still loading.
pub(in crate::app) fn play_artist_release(state: &mut AppState) -> Vec<Effect> {
    let Some((artist, uri, _)) = selected_release(state) else { return vec![] };
    let mut back = state.nav.back.clone();
    back.push(artist);
    if let Some(hit) = state.store.fresh(&uri).map(Listing::copy) {
        return play_album(state, uri, hit.into(), back);
    }
    if state.player.pending_album.as_ref().is_some_and(|(u, _)| *u == uri) {
        return vec![]; // already on its way
    }
    state.player.pending_album = Some((uri.clone(), back));
    vec![Effect::FetchTracks { context: uri, offset: 0 }]
}

/// Switch the track list to `uri`: as held when that's fresh (instant,
/// cursor where it was left), otherwise fetched.
pub(in crate::app) fn open_context(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    // Already on its way: opening it again mustn't fetch it twice.
    let shown = state.songs();
    if state.nav.list() == Some(uri.as_str()) && shown.loading && shown.items.is_empty() {
        return vec![];
    }
    state.nav.show_list(uri.clone());
    state.pending.song = None;
    let check: Vec<Effect> = check_saved(state, &uri).into_iter().collect();
    // Being updated: what's here will do until then.
    let kept = if updating(state, &uri) { state.store.held(&uri).is_some() } else { state.store.fresh(&uri).is_some() };
    if kept {
        state.store.show(&uri);
        // Opened anew: Spotify's order, like the name filter.
        state.sort_songs_by(None);
        return check;
    }
    state.store.put(&uri, Listing::awaited());
    state.nav.cursors.remove(&uri);
    // Being fetched to play (Ctrl+Enter): that reply fills the list too.
    if state.player.pending_album.as_ref().is_some_and(|(u, _)| *u == uri) {
        return check;
    }
    let mut fx = vec![Effect::FetchTracks { context: uri, offset: 0 }];
    fx.extend(check);
    fx
}

/// Show the list that's playing with the cursor on the current song: the copy
/// in memory, or rebuilt from the play queue (search results aren't cached).
/// No calls either way.
pub(in crate::app) fn go_to_playing(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.player.context.clone() else { return vec![] };
    state.nav.focus = Pane::Tracks;
    if matches!(state.nav.screen, Screen::Settings { .. }) {
        park_view(state); // the list behind it may be the one playing
    }
    let playing = state.player.track.as_ref().map(|t| t.uri.clone());
    let is_playing = |t: &Track| Some(&t.uri) == playing.as_ref();
    let on_screen = matches!(state.nav.screen, Screen::Tracks(_)) && state.nav.list() == Some(ctx.as_str());
    if !on_screen {
        park_view(state);
        // The list held follows edits, the queue doesn't. Read as far as the
        // queue, it's right even without the playing song: that one was removed.
        // A search held may be another one.
        let read = state.player.queue.next_offset();
        let right = |l: &Listing<Track>| l.next_offset() >= read || l.items.iter().any(is_playing);
        if ctx != "spotui:search" && state.store.held(&ctx).is_some_and(right) {
            drop_cut_sort(state, &ctx);
            state.store.show(&ctx);
        } else {
            state.store.put(&ctx, state.player.queue.copy());
            state.nav.cursors.insert(ctx.clone(), Cursor { selected: 0, sort: state.player.queue.sort });
        }
    }
    // Also when on screen: it may have been opened another way since.
    state.nav.back = state.player.back.clone();
    // The playing song must show, if it's still in the list.
    state.nav.show_list(ctx.clone());
    // The list on screen may have changed since: then the first copy will do.
    let at = state.player.queue.selected;
    let found = if state.songs().items.get(at).is_some_and(is_playing) {
        Some(at)
    } else {
        state.songs().items.iter().position(is_playing)
    };
    if let Some(i) = found {
        state.select_song(i);
    }
    check_saved(state, &ctx).into_iter().collect()
}
