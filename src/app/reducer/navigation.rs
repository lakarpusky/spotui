//! Opening lists, artist pages and settings, and going back.

use super::*;

pub(super) fn activate(state: &mut AppState) -> Vec<Effect> {
    // Enter on an edited query that hasn't gone out yet, or one that failed, sends it now.
    if let Overlay::Search { results: Loadable::NotLoaded | Loadable::Failed, .. } = &state.overlay {
        return send_search(state);
    }
    // Search overlay has priority when open.
    if let Overlay::Search { results: Loadable::Loaded(res), selected, query, .. } = &state.overlay {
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
                    state.back.clear();
                    remember(state, false);
                    state.tracks_duration = tracks.iter().map(|t| t.duration).sum();
                    // A new list: nothing of the last one's loading state.
                    let total = tracks.len() as u32;
                    state.tracks = Paged { items: tracks, total, selected, ..Default::default() };
                    state.active_context = Some("spotui:search".into());
                    state.tracks_filter.clear();
                    state.overlay = Overlay::None;
                    state.focus = Pane::Tracks;
                    return play_from_view(state, "spotui:search".into());
                }
            }
            SearchResults::Artists(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    // Opened before the overlay closes: the page takes its name from the result.
                    let fx = open_root(state, uri);
                    state.overlay = Overlay::None;
                    return fx;
                }
            }
            SearchResults::Albums(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    state.overlay = Overlay::None;
                    return open_root(state, uri);
                }
            }
        }
    }
    if searching(state) {
        return vec![];
    }

    match state.focus {
        Pane::Tracks => {
            match state.view {
                View::Artist(_) => return activate_artist_row(state),
                View::Settings(_) => return vec![],
                View::Tracks => {}
            }
            if let (Some(ctx), Some(t)) =
                (state.active_context.clone(), state.tracks.picked(&state.tracks_filter).cloned())
            {
                // The song playing goes on: trying would stop it for nothing.
                if !t.playable {
                    return fail(state, &unavailable(&t));
                }
                return play_from_view(state, ctx);
            }
        }
        Pane::Library => {
            let f = state.lib_filter();
            let uri = match state.lib_mode {
                LibraryMode::Playlists => state.playlists.picked(f).map(|p| p.uri.clone()),
                LibraryMode::Artists => state.artists.picked(f).map(|a| a.uri.clone()),
                LibraryMode::Albums => state.albums.picked(f).map(|a| a.uri.clone()),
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
pub(super) fn open_root(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    state.back.clear();
    // What was opened gets the keys, so the user can move in it at once.
    state.focus = Pane::Tracks;
    if uri.starts_with("spotify:artist:") {
        open_artist(state, uri, false)
    } else {
        open_list(state, uri)
    }
}

/// Show a track list (playlist, album, Liked Songs) in the main panel.
pub(super) fn open_list(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    park_view(state);
    open_context(state, uri)
}

/// Esc to a list `:go` left: as it was, however long ago, so the cursor is on
/// the same song at no cost.
pub(super) fn back_to_list(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    let Some(hit) = state.track_cache.peek(&uri).cloned() else {
        return open_list(state, uri);
    };
    park_view(state);
    remember(state, false);
    state.tracks_filter.clear();
    state.go_to_song = None;
    show_cached(state, hit);
    let check = check_saved(state, &uri);
    state.active_context = Some(uri);
    check.into_iter().collect()
}

/// `:go:artist` / `:go:album`: the page of the song under the cursor. Esc
/// comes back to it.
pub(super) fn go_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let Some(to @ ("artist" | "album")) = line.strip_prefix("go:") else {
        return fail(state, "Usage: :go:artist or :go:album");
    };
    let (Some(track), Some(from)) = (picked_song(state), state.active_context.clone()) else {
        return fail(state, "Put the cursor on a song first.");
    };
    let page = if to == "artist" { track.artist_uri } else { track.album_uri };
    let Some(page) = page else {
        return fail(state, &format!("“{}” has no {to} page on Spotify.", track.title));
    };
    if page == from {
        return fail(state, &format!("You're already on “{}”.", track.album));
    }
    // Search results too, which nothing else keeps.
    state.track_cache.put(&from, &state.tracks, state.tracks_duration, false);
    state.back.push(from);
    if to == "artist" {
        return open_artist(state, page, false);
    }
    let mut fx = open_list(state, page.clone());
    state.go_to_song = Some((page, track.uri));
    fx.extend(find_song(state));
    fx
}

/// Cursor on the song `:go:album` came from, reading a long album on until
/// it's in.
pub(super) fn find_song(state: &mut AppState) -> Vec<Effect> {
    let Some((album, song)) = &state.go_to_song else { return vec![] };
    if state.tracks.loading || state.active_context.as_ref() != Some(album) {
        return vec![];
    }
    if let Some(i) = state.tracks.items.iter().position(|t| t.uri == *song) {
        state.tracks.selected = i;
        state.go_to_song = None;
        return vec![];
    }
    let more = request_more_tracks(state);
    if more.is_empty() {
        state.go_to_song = None;
    }
    more
}

/// From memory when fresh, else one call. The name comes from the row opened.
/// `keep_filter` on Esc back from a release; opened anew, the filter resets.
pub(super) fn open_artist(state: &mut AppState, uri: Uri, keep_filter: bool) -> Vec<Effect> {
    let name = artist_name(state, &uri);
    park_view(state);
    // No track list behind the page, so keys that act on a track find none.
    remember(state, false);
    state.active_context = None;
    state.tracks_filter.clear();
    state.tracks = Paged::default();
    state.tracks_duration = Duration::ZERO;
    let mut page = state.artist_pages.remove(&uri).unwrap_or_else(|| ArtistPage::new(uri.clone(), name));
    if !keep_filter {
        filter::reset(&mut page);
    }
    state.view = View::Artist(page);
    clamp_artist_cursor(state);
    state.cover_asks.retain(|_, failed| !*failed);
    let mut fx = load_releases(state);
    fx.extend(check_saved(state, &uri));
    fx
}

/// Cursor on the last row (or `RELEASE_MARGIN` from the end), more to read, none in flight.
pub(super) fn wants_more_releases(state: &AppState) -> bool {
    let margin = RELEASE_MARGIN.max(state.artist_cols as usize);
    let View::Artist(page) = &state.view else { return false };
    // Name-filtered, more is read only from the last match.
    let margin = if page.name_filter.is_empty() { margin } else { 1 };
    page.shown().is_some_and(|list| !list.loading)
        && !page.fully_loaded()
        && page.selected + margin >= page.choices().len()
}

pub(super) fn more_releases(state: &mut AppState) -> Vec<Effect> {
    if !wants_more_releases(state) {
        return vec![];
    }
    next_releases(state)
}

/// A sort needs every release the filters leave room for: the next page of them,
/// one at a time.
pub(in crate::app) fn read_to_sort(state: &mut AppState) -> Vec<Effect> {
    let View::Artist(page) = &state.view else { return vec![] };
    if page.sort.is_none() || page.fully_loaded() || page.shown().is_none_or(|list| list.loading) {
        return vec![];
    }
    next_releases(state)
}

fn next_releases(state: &mut AppState) -> Vec<Effect> {
    let View::Artist(page) = &mut state.view else { return vec![] };
    // Read on from the filter's own group, so its exact total comes with this call.
    if page.source().is_none() {
        if let Some(kind) = page.filter.group() {
            page.seed_group(kind);
        }
    }
    let (uri, group) = (page.uri.clone(), page.source());
    let list = page.shown_mut();
    list.loading = true;
    vec![Effect::FetchReleases { uri, group, offset: list.items.len() as u32 }]
}

/// The name on the row the artist was opened from: the library list, a search
/// result (the overlay is still open while the page opens), or a song.
pub(super) fn artist_name(state: &AppState, uri: &str) -> String {
    if let Some(a) = state.artists.items.iter().find(|a| a.uri == uri) {
        return a.name.clone();
    }
    match &state.overlay {
        Overlay::Search { results: Loadable::Loaded(SearchResults::Artists(items)), .. } => {
            items.iter().find(|a| a.uri == uri).map(|a| a.name.clone()).unwrap_or_default()
        }
        _ => {
            let song = state.tracks.items.iter().find(|t| t.artist_uri.as_deref() == Some(uri));
            song.and_then(|t| t.artists.first().cloned()).unwrap_or_default()
        }
    }
}

/// The shown list's first page, if missing or past its TTL: one call.
pub(in crate::app) fn load_releases(state: &mut AppState) -> Vec<Effect> {
    let View::Artist(page) = &mut state.view else { return vec![] };
    if !page.releases_stale() || page.shown().is_some_and(|list| list.loading) {
        return vec![];
    }
    // Wait for the first page on its way: it may hold every release.
    if page.source().is_some() && page.fetched_at().is_none() && page.releases.loading {
        return vec![];
    }
    let (uri, group) = (page.uri.clone(), page.source());
    page.shown_mut().loading = true;
    vec![Effect::FetchReleases { uri, group, offset: 0 }]
}

/// `:settings`: over what's in the main panel, which Esc comes back to.
pub(super) fn open_settings(state: &mut AppState) -> Vec<Effect> {
    state.focus = Pane::Tracks;
    let artist = match &state.view {
        View::Settings(_) => return vec![],
        View::Artist(page) => Some(page.uri.clone()),
        View::Tracks => None,
    };
    park_view(state);
    state.view = View::Settings(SettingsPage { selected: 0, artist });
    vec![]
}

pub(super) fn close_settings(state: &mut AppState) -> Vec<Effect> {
    match std::mem::take(&mut state.view) {
        View::Settings(SettingsPage { artist: Some(uri), .. }) => open_artist(state, uri, true),
        _ => vec![],
    }
}

/// ←/→ on a settings row. Shuffle and repeat go the same way as their keys.
pub(super) fn change_setting(state: &mut AppState, row: Row, delta: i32) -> Vec<Effect> {
    match row {
        Row::Shuffle => return apply_action(state, Action::ToggleShuffle),
        Row::Repeat => {
            // Three modes in a ring: one back is two on.
            for _ in 0..delta.rem_euclid(3) {
                apply_action(state, Action::CycleRepeat);
            }
        }
        Row::LibraryWidth => state.lib_width = fit_width(i32::from(state.lib_width) + 2 * delta),
        Row::Quality => state.quality = state.quality.other(),
        Row::TrackView => {
            state.track_view = if state.track_view == ViewMode::List { ViewMode::Compact } else { ViewMode::List };
        }
        Row::ArtistView => {
            state.artist_view = if state.artist_view == ViewMode::Grid { ViewMode::List } else { ViewMode::Grid };
        }
        Row::AlbumColumn => state.album_column = !state.album_column,
        Row::TimeColumn => state.time_column = !state.time_column,
        Row::CoverEra => state.cover_era = state.cover_era.step(delta),
    }
    vec![]
}

/// Leave the current screen. An artist page goes back into the cache.
pub(super) fn park_view(state: &mut AppState) {
    let View::Artist(mut page) = std::mem::take(&mut state.view) else { return };
    // A sort cut short by leaving is dropped, not taken up again unasked.
    if page.sort.is_some() && !page.fully_loaded() {
        page.sort = None;
    }
    if state.artist_pages.len() >= ARTIST_PAGES_CAP && !state.artist_pages.contains_key(&page.uri) {
        // Never a page Esc or `g` leads back to.
        let kept = |u: &Uri| state.back.contains(u) || state.playing_back.contains(u);
        let oldest = state
            .artist_pages
            .iter()
            .filter(|(u, _)| !kept(u))
            .min_by_key(|(_, p)| p.fetched_at())
            .map(|(u, _)| u.clone());
        if let Some(uri) = oldest {
            state.artist_pages.remove(&uri);
        }
    }
    state.artist_pages.insert(page.uri.clone(), page);
}

/// The artist page `uri`, on screen or cached.
pub(super) fn artist_page_mut<'a>(state: &'a mut AppState, uri: &str) -> Option<&'a mut ArtistPage> {
    match &mut state.view {
        View::Artist(page) if page.uri == uri => Some(page),
        _ => state.artist_pages.get_mut(uri),
    }
}

/// Keep the artist page cursor on a row that exists as rows come and go.
pub(super) fn clamp_artist_cursor(state: &mut AppState) {
    if let View::Artist(page) = &mut state.view {
        let n = page.choices().len();
        page.selected = page.selected.min(n.saturating_sub(1));
    }
}

pub(super) fn selected_release(state: &AppState) -> Option<(Uri, Uri, u32)> {
    let View::Artist(page) = &state.view else { return None };
    let r = page.shown()?.items.get(*page.choices().get(page.selected)?)?;
    Some((page.uri.clone(), r.uri.clone(), r.track_count))
}

/// Enter: open the release (Esc comes back).
pub(super) fn activate_artist_row(state: &mut AppState) -> Vec<Effect> {
    let Some((artist, uri, _)) = selected_release(state) else { return vec![] };
    state.back.push(artist);
    open_list(state, uri)
}

/// Ctrl+Enter: play the release in place, from the track cache or one call.
/// A newer pick replaces one still loading.
pub(super) fn play_artist_release(state: &mut AppState) -> Vec<Effect> {
    let Some((artist, uri, _)) = selected_release(state) else { return vec![] };
    let mut back = state.back.clone();
    back.push(artist);
    if let Some(hit) = state.track_cache.fresh(&uri).filter(|h| !h.items.is_empty()).cloned() {
        return play_album(state, uri, hit.into(), back);
    }
    if state.pending_album.as_ref().is_some_and(|(u, _)| *u == uri) {
        return vec![]; // already on its way
    }
    state.pending_album = Some((uri.clone(), back));
    vec![Effect::FetchTracks { context: uri, offset: 0 }]
}

/// Switch the track list to `uri`: from the cache when it's fresh (instant,
/// cursor where it was left), otherwise fetched.
pub(super) fn open_context(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    // Already on its way: opening it again mustn't fetch it twice.
    if state.active_context.as_deref() == Some(uri.as_str()) && state.tracks.loading && state.tracks.items.is_empty() {
        return vec![];
    }
    remember(state, false);
    state.active_context = Some(uri.clone());
    state.tracks_filter.clear();
    state.go_to_song = None;
    let check: Vec<Effect> = check_saved(state, &uri).into_iter().collect();
    // Being updated: what's here will do until then.
    let hit = if updating(state, &uri) { state.track_cache.peek(&uri) } else { state.track_cache.fresh(&uri) };
    if let Some(hit) = hit.cloned() {
        show_cached(state, hit);
        // Opened anew: Spotify's order, like the name filter.
        state.tracks.sort = None;
        return check;
    }
    state.tracks = Paged { loading: true, ..Default::default() };
    state.tracks_duration = Duration::ZERO;
    // Being fetched to play (Ctrl+Enter): that reply fills the list too.
    if state.pending_album.as_ref().is_some_and(|(u, _)| *u == uri) {
        return check;
    }
    let mut fx = vec![Effect::FetchTracks { context: uri, offset: 0 }];
    fx.extend(check);
    fx
}
