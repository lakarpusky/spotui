//! The reducer: the only place `AppState` mutates. Pure and synchronous — it
//! takes an Action, updates state, and returns Effects for the runtime to
//! perform. No awaits, no I/O, no framework types.

use std::time::{Duration, Instant};

use super::action::{Action, Effect};
use super::model::{self, Connection, Loadable, RepeatMode, Track, Uri};
use super::ports::{LengthPage, Page};
use super::state::{step, AppState, ArtistPage, Background, LibraryMode, Overlay, Paged, Pane, View};

const LOAD_MARGIN: usize = 10;
/// Artist releases come 10 per call, so the next page waits until the cursor
/// is this close to the end.
const RELEASE_MARGIN: usize = 3;
/// Search pages are only 10 long, so page in a little before the end.
const SEARCH_MARGIN: usize = 3;
/// Typing pause after which the query is sent.
const SEARCH_IDLE: Duration = Duration::from_millis(300);
/// Cap on cached covers (each ~12 KB); cleared wholesale when exceeded.
const COVER_CACHE_CAP: usize = 128;
/// How long an error stays on screen.
const ERROR_TTL: Duration = Duration::from_secs(8);
/// Rows either side of the cursor that background work looks at: about a
/// screenful, never the whole list.
const BACKGROUND_WINDOW: usize = 25;
/// Longer playlists show their track count only: summing them costs too many calls.
const LENGTH_MAX_TRACKS: u32 = 2000;
/// Artist pages kept for instant revisits.
const ARTIST_PAGES_CAP: usize = 16;
/// Tracks that may fail to load in a row before playback stops.
const MAX_FAILED_IN_ROW: u8 = 3;

fn set_error(state: &mut AppState, msg: String) {
    let msg = if msg.trim().is_empty() { "Something went wrong, and Spotify gave no details.".into() } else { msg };
    state.last_error = Some(msg);
    state.error_at = Instant::now();
}

pub fn reduce(state: &mut AppState, action: Action) -> Vec<Effect> {
    use Action::*;
    match action {
        FocusPane(p) => {
            state.focus = p;
            vec![]
        }
        SetLibraryMode(mode) => {
            state.focus = Pane::Library;
            state.lib_mode = mode;
            // Artists and albums load the first time they're shown.
            match mode {
                LibraryMode::Artists if state.artists.items.is_empty() && !state.artists.loading => {
                    state.artists.loading = true;
                    vec![Effect::FetchArtists { after: None }]
                }
                LibraryMode::Albums if state.albums.items.is_empty() && !state.albums.loading => {
                    state.albums.loading = true;
                    vec![Effect::FetchAlbums { offset: 0 }]
                }
                _ => vec![],
            }
        }
        CyclePane => {
            state.focus = state.focus.next();
            vec![]
        }
        ResizePane(delta) => {
            let w = match state.focus {
                Pane::Library => &mut state.lib_width,
                Pane::NowPlaying => &mut state.np_width,
                Pane::Tracks => return vec![],
            };
            *w = (*w as i32 + delta).clamp(14, 60) as u16;
            vec![]
        }
        MoveSelection(delta) => move_selection(state, delta),
        MoveAcross(delta) => {
            if state.focus != Pane::Tracks {
                return vec![];
            }
            if let View::Artist(page) = &mut state.view {
                let n = page.choices().len();
                page.selected = step(page.selected, n, delta, !page.releases.has_more());
            }
            more_releases(state)
        }
        ArtistColumns(n) => {
            state.artist_cols = n.max(1);
            vec![]
        }
        ActivateSelection => activate(state),
        PlaySelection => match (&state.overlay, &state.view, state.focus) {
            (Overlay::None, View::Artist(_), Pane::Tracks) => play_artist_release(state),
            _ => activate(state),
        },

        // No stream to drive: remember the choice for when it's back.
        TogglePlay if state.connection != model::Connection::Online => {
            state.resume_on_reconnect = !state.resume_on_reconnect;
            vec![]
        }
        TogglePlay => {
            // Reducer owns the decision; the port has explicit pause/resume.
            if state.playback.is_playing {
                // Freeze the bar at the real position, then stop extrapolating.
                state.playback.progress = state.display_progress();
                state.playback.is_playing = false;
                state.last_sync = Instant::now();
                vec![Effect::Pause]
            } else {
                state.playback.is_playing = true;
                state.last_sync = Instant::now();
                vec![Effect::Resume]
            }
        }
        Next => skip(state, 1),
        Previous => skip(state, -1),
        SeekBy(secs) => {
            // We own playback state (no poll to correct it), so update locally.
            let pos_s = (state.display_progress().as_secs() as i64 + secs).max(0) as u32;
            state.playback.progress = Duration::from_secs(pos_s as u64);
            state.last_sync = Instant::now();
            vec![Effect::Seek { position_ms: pos_s * 1000 }]
        }
        VolumeBy(delta) => {
            let v = (state.playback.volume as i16 + delta as i16).clamp(0, 100) as u8;
            state.playback.volume = v;
            vec![Effect::SetVolume(v)]
        }
        ToggleShuffle => {
            state.playback.shuffle = !state.playback.shuffle;
            if state.playback.shuffle {
                rebuild_shuffle_order(state);
            } else {
                state.shuffle_order.clear();
                state.shuffle_cursor = 0;
            }
            state.queue = upcoming(state, 10);
            vec![]
        }
        CycleRepeat => {
            state.playback.repeat = state.playback.repeat.cycle();
            state.queue = upcoming(state, 10);
            vec![]
        }

        OpenSearch => {
            state.overlay = Overlay::Search {
                query: String::new(),
                category: model::SearchCategory::Songs,
                results: Loadable::NotLoaded,
                selected: 0,
                total: 0,
                fetched: 0,
                loading_more: false,
            };
            vec![]
        }
        SearchInput(c) => search_edit(state, |q| q.push(c)),
        SearchBackspace => search_edit(state, |q| {
            q.pop();
        }),
        Action::SearchCategory(cat) => {
            if let Overlay::Search { category, query, .. } = &mut state.overlay {
                *category = cat;
                let due = search_terms(query).len() >= 2;
                clear_search_results(state);
                if due {
                    state.search_due = Some(Instant::now() + SEARCH_IDLE);
                }
            }
            vec![]
        }
        CloseSearch | CloseOverlay => {
            state.search_due = None;
            // A search error belongs to the search; don't carry it back to the list.
            if let Overlay::Search { results: Loadable::Failed(_), .. } = &state.overlay {
                state.last_error = None;
            }
            state.overlay = Overlay::None;
            vec![]
        }

        OpenCommand => {
            state.overlay = Overlay::Command { input: String::new() };
            vec![]
        }
        CommandInput(c) => {
            if let Overlay::Command { input } = &mut state.overlay {
                input.push(c);
            }
            vec![]
        }
        CommandBackspace => {
            if let Overlay::Command { input } = &mut state.overlay {
                input.pop();
            }
            vec![]
        }
        SubmitCommand => submit_command(state),

        LoadedPlaylists(p) => {
            state.playlists.absorb(p);
            vec![]
        }
        LoadedPlaylistLengths { uri, offset, page } => playlist_length_page(state, uri, offset, page),
        LoadedArtists(p) => {
            state.artists.absorb(p);
            // Rows show what's already on disk from earlier visits: no HTTP.
            let uris: Vec<Uri> =
                state.artists.items.iter().map(|a| a.uri.clone()).filter(|u| state.release_totals.get(u).is_none()).collect();
            if uris.is_empty() { vec![] } else { vec![Effect::PeekReleases { uris }] }
        }
        PeekedReleases(found) => {
            for (uri, total) in found {
                if state.release_totals.get(&uri).is_none() {
                    state.release_totals.put(&uri, total);
                }
            }
            vec![]
        }
        LoadedAlbums(p) => {
            state.albums.absorb(p);
            let covers: Vec<Effect> = state.albums.items.iter()
                .filter_map(|a| a.cover_url.as_deref())
                .filter(|u| !state.cover_cache.contains_key(*u))
                .map(|u| Effect::FetchCover { url: u.to_string() })
                .collect();
            covers
        }
        LoadedTracks(ctx, p) => {
            // An album picked to play (Ctrl+Enter on an artist page) plays once its
            // first page is in; the same page also fills the list if it's on screen.
            let picked = (p.offset == 0 && state.pending_album.as_deref() == Some(ctx.as_str()))
                .then(|| Paged { items: p.items.clone(), total: p.total, selected: 0, loading: false });
            let mut fx = tracks_loaded(state, ctx.clone(), p);
            if let Some(list) = picked {
                state.pending_album = None;
                fx.extend(play_album(state, ctx, list));
            }
            fx
        }
        LoadedCover(url, cover) => {
            // LRU: move to back on hit, evict front when over capacity.
            if state.cover_cache.contains_key(&url) {
                if let Some(pos) = state.cover_order.iter().position(|u| u == &url) {
                    if let Some(u) = state.cover_order.remove(pos) {
                        state.cover_order.push_back(u);
                    }
                }
            } else {
                while state.cover_cache.len() >= COVER_CACHE_CAP {
                    if let Some(old) = state.cover_order.pop_front() {
                        state.cover_cache.remove(&old);
                    } else {
                        break;
                    }
                }
                state.cover_order.push_back(url.clone());
            }
            state.cover_cache.insert(url, cover);
            vec![]
        }
        LoadedSearch { query: q, cat, offset, page } => {
            if let Overlay::Search { category, query, results, selected, total, fetched, loading_more } =
                &mut state.overlay
            {
                // Drop replies for an older query or another category.
                if *category != cat || search_terms(query) != q {
                    return vec![];
                }
                let raw = page.results.len() as u32;
                *total = page.total;
                *fetched = offset + raw;
                *loading_more = false;
                match results {
                    Loadable::Loaded(loaded) if offset > 0 => loaded.extend_unique(page.results),
                    _ => {
                        *results = Loadable::Loaded(page.results.deduped());
                        *selected = 0;
                    }
                }
                // Repeats can leave the list short; keep paging so the cursor
                // isn't left waiting at the end.
                if let Loadable::Loaded(loaded) = results {
                    if raw > 0 && *fetched < *total && *selected + SEARCH_MARGIN >= loaded.len() {
                        *loading_more = true;
                        return vec![Effect::Search { query: search_terms(query), cat, offset: *fetched }];
                    }
                }
            }
            vec![]
        }
        LoadedReleases(uri, releases) => {
            if let Some(page) = artist_page_mut(state, &uri) {
                page.add_releases(releases);
                // The library row's release count comes free with the page.
                let total = page.releases.total;
                state.release_totals.put(&uri, total);
            }
            clamp_artist_cursor(state);
            release_covers(state)
        }
        GoToPlaying => go_to_playing(state),
        Back => match state.back.pop() {
            Some(uri) => open_artist(state, uri),
            None => vec![],
        },
        TrackEnded => {
            state.failed_in_row = 0;
            advance(state)
        }
        Connection(c) => connection_changed(state, c),
        Reconnect => vec![Effect::Reconnect],
        // The stream is down: failures are expected, and nothing should skip.
        PlaybackFailed(_) if state.connection != model::Connection::Online => vec![],
        PlaybackFailed(msg) => {
            set_error(state, format!("playback failed: {msg}"));
            // Unavailable/stopped: skip to the next track instead of stalling,
            // but not through the whole list when nothing can play.
            if msg.contains("unavailable") || msg.contains("stopped") {
                state.failed_in_row += 1;
                if state.failed_in_row < MAX_FAILED_IN_ROW {
                    return advance(state);
                }
                state.failed_in_row = 0;
                set_error(
                    state,
                    "Several tracks in a row couldn't play. Check your connection, press R for a fresh connection to Spotify, then play a track again.".into(),
                );
            }
            state.playback.is_playing = false;
            state.playback.progress = state.display_progress();
            state.last_sync = Instant::now();
            vec![]
        }
        VolumeSynced(v) => {
            state.playback.volume = v.min(100);
            vec![]
        }
        Tick => {
            if state.last_error.is_some() && state.error_at.elapsed() >= ERROR_TTL {
                state.last_error = None;
            }
            let mut fx = due_search(state);
            fx.extend(next_background(state));
            fx
        }
        PortFailed(msg) => {
            state.tracks.loading = false;
            state.play_queue.loading = false;
            state.pending_advance = false;
            state.pending_album = None;
            if let View::Artist(page) = &mut state.view {
                page.releases.loading = false;
            }
            for page in state.artist_pages.values_mut() {
                page.releases.loading = false;
            }
            state.playlists.loading = false;
            if let Overlay::Search { results, loading_more, .. } = &mut state.overlay {
                *loading_more = false;
                if matches!(results, Loadable::Loading) {
                    *results = Loadable::Failed(msg.clone());
                }
            }
            set_error(state, msg);
            vec![]
        }
        Quit => {
            state.should_quit = true;
            vec![]
        }
    }
}

/// A page of `ctx`'s tracks: it joins the list on screen and/or the play
/// queue when it continues them.
fn tracks_loaded(state: &mut AppState, ctx: Uri, p: Page<Track>) -> Vec<Effect> {
    // A page joins a list only if it continues it, so a stale page
    // (the user switched lists meanwhile) or a repeated one is dropped.
    let continues = |list: &Paged<Track>| p.offset as usize == list.items.len();
    let for_view = state.active_context.as_deref() == Some(ctx.as_str()) && continues(&state.tracks);
    let for_queue = state.playing_context.as_deref() == Some(ctx.as_str()) && continues(&state.play_queue);
    if !for_view && !for_queue {
        return vec![];
    }
    let first_page = p.offset == 0;
    if for_queue {
        state.play_queue.absorb(Page { items: p.items.clone(), offset: p.offset, total: p.total });
        if state.playback.shuffle {
            rebuild_shuffle_order(state);
        }
    }
    if for_view {
        state.tracks.absorb(p);
        remember(state, first_page);
        clamp_artist_cursor(state);
        state.tracks_duration = state.tracks.items.iter().map(|t| t.duration).sum();
        // A fully loaded playlist gives its exact stats for free.
        if !state.tracks.has_more() {
            if let Some(pl) = state.playlists.items.iter_mut().find(|pl| pl.uri == ctx) {
                pl.track_count = state.tracks.items.len() as u32;
                state.playlist_lengths.put(&ctx, Some(state.tracks_duration));
            }
        }
        state.last_error = None;
    }
    if for_queue && state.pending_advance {
        state.pending_advance = false;
        return advance(state);
    }
    vec![]
}

/// Start the next background job unless one is running: the row nearest the
/// cursor, in the library list on screen, whose extra info isn't cached or
/// has gone stale.
fn next_background(state: &mut AppState) -> Vec<Effect> {
    if state.background.is_some() {
        return vec![];
    }
    let (job, effect) = match state.lib_mode {
        LibraryMode::Playlists => {
            let Some(p) = near_cursor(&state.playlists).find(|p| !state.playlist_lengths.is_fresh(&p.uri)) else {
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
fn near_cursor<T>(list: &Paged<T>) -> impl Iterator<Item = &T> {
    let (sel, len) = (list.selected, list.items.len());
    (0..=BACKGROUND_WINDOW)
        .flat_map(move |d| [Some(sel + d), if d > 0 { sel.checked_sub(d) } else { None }])
        .flatten()
        .filter(move |&i| i < len)
        .map(move |i| &list.items[i])
}

fn playlist_length_page(state: &mut AppState, uri: Uri, offset: u32, page: Option<LengthPage>) -> Vec<Effect> {
    let Some(Background::PlaylistLength { uri: job, offset: at, sum }) = &mut state.background else {
        return vec![];
    };
    if *job != uri || *at != offset {
        return vec![];
    }
    let length = match page {
        None => None,
        Some(page) => {
            if let Some(p) = state.playlists.items.iter_mut().find(|p| p.uri == uri) {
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
    state.playlist_lengths.put(&uri, length);
    state.background = None;
    next_background(state)
}

/// A fetch for `url` if it's present and not already cached.
fn want_cover(state: &AppState, url: Option<&str>) -> Option<Effect> {
    let url = url?;
    if url.is_empty() || state.cover_cache.contains_key(url) {
        return None;
    }
    Some(Effect::FetchCover { url: url.to_string() })
}

/// Start a track: load it into the player and refresh the local state (queue
/// and album art). The queue is derived from the loaded list, since we own
/// playback and don't ask Spotify for a device queue any more.
fn start_track(state: &mut AppState, context: Uri, t: Track) -> Vec<Effect> {
    state.playback.track = Some(t.clone());
    state.playback.is_playing = true;
    state.playback.progress = Duration::ZERO;
    state.last_sync = Instant::now();
    state.queue = upcoming(state, 10);
    let mut effects = Vec::new();
    if state.connection == Connection::Online {
        effects.push(Effect::Play { context, track: t.uri.clone(), position_ms: 0, paused: false });
    } else {
        // It plays once the stream is back.
        state.playback.is_playing = false;
        state.resume_on_reconnect = true;
    }
    if let Some(e) = want_cover(state, t.cover_url.as_deref()) {
        effects.push(e);
    }
    if let Some(e) = want_cover(state, state.queue.first().and_then(|q| q.cover_url.as_deref())) {
        effects.push(e);
    }
    effects
}

/// The stream dropped or came back. While it's down the progress bar holds
/// still; once it's back the track reloads where it stopped, because the new
/// connection has nothing loaded.
fn connection_changed(state: &mut AppState, c: Connection) -> Vec<Effect> {
    let was_online = state.connection == Connection::Online;
    if was_online && c != Connection::Online {
        state.playback.progress = state.display_progress();
        state.last_sync = Instant::now();
        state.resume_on_reconnect = state.playback.is_playing;
        state.playback.is_playing = false;
    }
    let back_online = !was_online && c == Connection::Online;
    state.connection = c;
    if !back_online {
        return vec![];
    }
    state.failed_in_row = 0;
    let play = std::mem::take(&mut state.resume_on_reconnect);
    let Some(t) = state.playback.track.clone() else { return vec![] };
    state.playback.is_playing = play;
    state.last_sync = Instant::now();
    vec![Effect::Play {
        context: state.playing_context.clone().unwrap_or_default(),
        track: t.uri,
        position_ms: state.playback.progress.as_millis() as u32,
        paused: !play,
    }]
}

/// Show the list that's playing with the cursor on the current song. Rebuilt
/// from the play queue, so it costs no calls and works for search results
/// too (which aren't cached).
fn go_to_playing(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.playing_context.clone() else { return vec![] };
    state.focus = Pane::Tracks;
    let on_screen = matches!(state.view, View::Tracks) && state.active_context.as_deref() == Some(ctx.as_str());
    if !on_screen {
        park_view(state);
        state.back.clear();
        remember(state, false);
        state.active_context = Some(ctx);
        let q = &state.play_queue;
        state.tracks = Paged { items: q.items.clone(), total: q.total, selected: 0, loading: false };
        state.tracks_duration = state.tracks.items.iter().map(|t| t.duration).sum();
    }
    let playing = state.playback.track.as_ref().map(|t| t.uri.as_str());
    if let Some(i) = state.tracks.items.iter().position(|t| Some(t.uri.as_str()) == playing) {
        state.tracks.selected = i;
    }
    vec![]
}

/// Start `t` from the list on screen: that list becomes the play queue.
fn play_from_view(state: &mut AppState, context: Uri, t: Track) -> Vec<Effect> {
    let list = Paged { items: state.tracks.items.clone(), total: state.tracks.total, selected: 0, loading: false };
    play_list(state, context, list, t)
}

/// An album from an artist page, from track 1, with it as the queue. Kept in
/// the track cache, so playing it again costs nothing.
fn play_album(state: &mut AppState, album: Uri, list: Paged<Track>) -> Vec<Effect> {
    let Some(first) = list.items.first().cloned() else { return vec![] };
    let duration = list.items.iter().map(|t| t.duration).sum();
    state.track_cache.put(&album, &list, duration, true);
    play_list(state, album, list, first)
}

/// Start `t` with `list` (from `context`) as the play queue.
fn play_list(state: &mut AppState, context: Uri, list: Paged<Track>, t: Track) -> Vec<Effect> {
    state.failed_in_row = 0;
    state.pending_album = None;
    state.playing_name = state.context_name(&context);
    state.playing_context = Some(context.clone());
    state.play_queue = list;
    state.pending_advance = false;
    state.playback.track = Some(t.clone());
    if state.playback.shuffle {
        rebuild_shuffle_order(state);
    }
    start_track(state, context, t)
}

/// The songs coming up, in the order they'll play: shuffle order when
/// shuffling, and the start of the list again on repeat-all once the whole
/// list has played. Repeat-one isn't spelled out here (↻¹ shows it), so
/// "Next:" names the song `n` moves to.
fn upcoming(state: &AppState, n: usize) -> Vec<Track> {
    let items = &state.play_queue.items;
    let order: Vec<usize> = if state.playback.shuffle {
        state.shuffle_order.iter().skip(state.shuffle_cursor + 1).copied().collect()
    } else {
        let start = state
            .playback
            .track
            .as_ref()
            .and_then(|cur| items.iter().position(|t| t.uri == cur.uri))
            .map(|i| i + 1)
            .unwrap_or(0);
        (start..items.len()).collect()
    };
    let next: Vec<Track> = order.into_iter().take(n).filter_map(|i| items.get(i).cloned()).collect();
    if next.is_empty() && state.playback.repeat == RepeatMode::Context && !state.play_queue.has_more() {
        return items.first().cloned().into_iter().collect();
    }
    next
}

/// Rebuilds the shuffled index order of the play queue.
/// Places the current track (if any) at the front so we don't immediately re-pick it.
fn rebuild_shuffle_order(state: &mut AppState) {
    let len = state.play_queue.items.len();
    if len == 0 {
        state.shuffle_order.clear();
        state.shuffle_cursor = 0;
        return;
    }
    let mut order: Vec<usize> = (0..len).collect();
    let seed = state.last_sync.elapsed().as_nanos() as usize;
    for i in (1..len).rev() {
        let j = seed.wrapping_add(i) % (i + 1);
        order.swap(i, j);
    }
    if let Some(cur) = &state.playback.track {
        if let Some(pos) = state.play_queue.items.iter().position(|t| t.uri == cur.uri) {
            if let Some(idx) = order.iter().position(|&i| i == pos) {
                order.swap(0, idx);
            }
        }
    }
    state.shuffle_order = order;
    state.shuffle_cursor = 0;
}

/// The track `delta` places from the current one in the play queue.
/// Returns None if we need more tracks from the API.
fn next_track(state: &AppState, delta: i32) -> Option<Track> {
    let items = &state.play_queue.items;
    if items.is_empty() {
        return None;
    }

    // Shuffle walks its own order both ways, so Previous returns to the song heard before.
    if state.playback.shuffle {
        let idx = state.shuffle_cursor as i32 + delta;
        if idx < 0 {
            return None;
        }
        return state.shuffle_order.get(idx as usize).and_then(|&i| items.get(i).cloned());
    }

    let cur = state.playback.track.as_ref()?;
    let idx = items.iter().position(|t| t.uri == cur.uri)? as i32 + delta;
    if idx < 0 || idx as usize >= items.len() {
        return None;
    }
    items.get(idx as usize).cloned()
}

/// Manual skip (n / p keys). Previous always goes to the prior track (in shuffle
/// order while shuffling), and does nothing on the first one. May request more
/// tracks when crossing a page boundary.
fn skip(state: &mut AppState, delta: i32) -> Vec<Effect> {
    // Pick first, then move the cursor (as `advance` does), or each press skips one.
    let next = next_track(state, delta);
    if next.is_some() && state.playback.shuffle {
        state.shuffle_cursor = (state.shuffle_cursor as i32 + delta) as usize;
    }

    match (state.playing_context.clone(), next) {
        (Some(ctx), Some(t)) => start_track(state, ctx, t),
        (Some(ctx), None) if delta > 0 && state.play_queue.has_more() && !state.play_queue.loading => {
            state.pending_advance = true;
            state.play_queue.loading = true;
            vec![Effect::FetchTracks { context: ctx, offset: state.play_queue.items.len() as u32 }]
        }
        _ => vec![],
    }
}

/// Fired when the player finishes a track: advance per repeat mode, or stop at
/// the end of the list. Requests the next page when the loaded list is exhausted.
fn advance(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.playing_context.clone() else { return vec![] };
    if state.playback.repeat == RepeatMode::Track {
        if let Some(t) = state.playback.track.clone() {
            return start_track(state, ctx, t);
        }
    }
    if let Some(t) = next_track(state, 1) {
        if state.playback.shuffle {
            state.shuffle_cursor = (state.shuffle_cursor + 1).min(state.shuffle_order.len().saturating_sub(1));
        }
        return start_track(state, ctx, t);
    }
    if state.play_queue.has_more() && !state.play_queue.loading {
        state.pending_advance = true;
        state.play_queue.loading = true;
        return vec![Effect::FetchTracks { context: ctx, offset: state.play_queue.items.len() as u32 }];
    }
    if state.playback.repeat == RepeatMode::Context {
        if let Some(t) = state.play_queue.items.first().cloned() {
            return start_track(state, ctx, t);
        }
    }
    state.playback.is_playing = false;
    vec![]
}

fn move_selection(state: &mut AppState, delta: i32) -> Vec<Effect> {
    // Search overlay captures movement when open.
    if let Overlay::Search { results: Loadable::Loaded(res), selected, total, fetched, loading_more, query, category } =
        &mut state.overlay
    {
        let len = res.len();
        let has_more = *fetched < *total;
        *selected = step(*selected, len, delta, !has_more);
        if has_more && !*loading_more && *selected + SEARCH_MARGIN >= len {
            *loading_more = true;
            return vec![Effect::Search { query: search_terms(query), cat: *category, offset: *fetched }];
        }
        return vec![];
    }
    match state.focus {
        Pane::Library => match state.lib_mode {
            LibraryMode::Playlists => {
                let list = &mut state.playlists;
                list.move_by(delta);
                if list.wants_more(LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchPlaylists { offset: list.items.len() as u32 }];
                }
            }
            LibraryMode::Artists => {
                let list = &mut state.artists;
                list.move_by(delta);
                if list.wants_more(LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchArtists { after: list.items.last().map(|a| a.uri.clone()) }];
                }
            }
            LibraryMode::Albums => {
                let list = &mut state.albums;
                list.move_by(delta);
                if list.wants_more(LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchAlbums { offset: list.items.len() as u32 }];
                }
            }
        },
        Pane::Tracks => {
            if let View::Artist(page) = &mut state.view {
                page.move_rows(delta, state.artist_cols as usize, !page.releases.has_more());
                return more_releases(state);
            }
            state.tracks.move_by(delta);
            if state.tracks.near_end(LOAD_MARGIN) {
                return request_more_tracks(state);
            }
        }
        Pane::NowPlaying => {}
    }
    vec![]
}

fn activate(state: &mut AppState) -> Vec<Effect> {
    // Enter on an edited query that hasn't gone out yet sends it now.
    if let Overlay::Search { results: Loadable::NotLoaded, .. } = &state.overlay {
        return send_search(state);
    }
    // Search overlay has priority when open.
    if let Overlay::Search { results: Loadable::Loaded(res), selected, query, .. } = &state.overlay {
        let selected = *selected;
        match res {
            crate::app::model::SearchResults::Tracks(tracks) => {
                if let Some(t) = tracks.get(selected).cloned() {
                    let tracks = tracks.clone();
                    let query = search_terms(query);
                    park_view(state);
                    state.search_query = Some(query);
                    state.back.clear();
                    remember(state, false);
                    state.tracks.items = tracks.clone();
                    state.tracks.total = tracks.len() as u32;
                    state.tracks.selected = selected;
                    state.tracks_duration = tracks.iter().map(|t| t.duration).sum();
                    state.active_context = Some("spotui:search".into());
                    state.overlay = Overlay::None;
                    state.focus = Pane::Tracks;
                    return play_from_view(state, "spotui:search".into(), t);
                }
            }
            crate::app::model::SearchResults::Artists(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    // Opened before the overlay closes: the page takes its name from the result.
                    let fx = open_root(state, uri);
                    state.overlay = Overlay::None;
                    return fx;
                }
            }
            crate::app::model::SearchResults::Albums(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    state.overlay = Overlay::None;
                    return open_root(state, uri);
                }
            }
        }
    }

    match state.focus {
        Pane::Tracks => {
            if matches!(state.view, View::Artist(_)) {
                return activate_artist_row(state);
            }
            if let (Some(ctx), Some(t)) =
                (state.active_context.clone(), state.tracks.items.get(state.tracks.selected).cloned())
            {
                return play_from_view(state, ctx, t);
            }
        }
        Pane::Library => {
            let uri = match state.lib_mode {
                LibraryMode::Playlists => state.playlists.items.get(state.playlists.selected).map(|p| p.uri.clone()),
                LibraryMode::Artists => state.artists.items.get(state.artists.selected).map(|a| a.uri.clone()),
                LibraryMode::Albums => state.albums.items.get(state.albums.selected).map(|a| a.uri.clone()),
            };
            if let Some(uri) = uri {
                return open_root(state, uri);
            }
        }
        Pane::NowPlaying => {}
    }
    vec![]
}

/// Open something from the library or search. It starts a fresh trail, so
/// Esc has no artist page to go back to.
fn open_root(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    state.back.clear();
    // What was opened gets the keys, so the user can move in it at once.
    state.focus = Pane::Tracks;
    if uri.starts_with("spotify:artist:") {
        open_artist(state, uri)
    } else {
        open_list(state, uri)
    }
}

/// Show a track list (playlist, album, Liked Songs) in the main panel.
fn open_list(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    park_view(state);
    open_context(state, uri)
}

/// Show an artist's page: their albums and singles, from memory when fresh,
/// else one call. The name comes from the row it was opened from, so there's
/// no `/artists/{id}` call.
fn open_artist(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    let name = artist_name(state, &uri);
    park_view(state);
    // No track list behind the page, so keys that act on a track find none.
    remember(state, false);
    state.active_context = None;
    state.tracks = Paged::default();
    state.tracks_duration = Duration::ZERO;
    let page = state.artist_pages.remove(&uri).unwrap_or_else(|| ArtistPage::new(uri.clone(), name));
    state.view = View::Artist(page);
    clamp_artist_cursor(state);
    let mut fx = release_covers(state);
    fx.extend(load_releases(state));
    fx
}

/// The next 10 releases once the cursor is on the grid's last row, or within
/// `RELEASE_MARGIN` of the end.
fn more_releases(state: &mut AppState) -> Vec<Effect> {
    let margin = RELEASE_MARGIN.max(state.artist_cols as usize);
    let View::Artist(page) = &mut state.view else { return vec![] };
    if page.releases.has_more() && !page.releases.loading && page.selected + margin >= page.choices().len() {
        page.releases.loading = true;
        let offset = page.releases.items.len() as u32;
        return vec![Effect::FetchReleases { uri: page.uri.clone(), offset }];
    }
    vec![]
}

/// Covers (image CDN, no Web API call) for the releases on the page that
/// aren't in the cover cache.
fn release_covers(state: &AppState) -> Vec<Effect> {
    let View::Artist(page) = &state.view else { return vec![] };
    page.releases.items.iter().filter_map(|r| want_cover(state, r.cover_url.as_deref())).collect()
}

/// The name on the row the artist was opened from: the library list, or a
/// search result (the overlay is still open while the page opens).
fn artist_name(state: &AppState, uri: &str) -> String {
    if let Some(a) = state.artists.items.iter().find(|a| a.uri == uri) {
        return a.name.clone();
    }
    match &state.overlay {
        Overlay::Search { results: Loadable::Loaded(crate::app::model::SearchResults::Artists(items)), .. } => {
            items.iter().find(|a| a.uri == uri).map(|a| a.name.clone()).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// The first page of releases when they're missing or stale: one call.
fn load_releases(state: &mut AppState) -> Vec<Effect> {
    let View::Artist(page) = &mut state.view else { return vec![] };
    if !page.releases_stale() || page.releases.loading {
        return vec![];
    }
    page.releases.loading = true;
    vec![Effect::FetchReleases { uri: page.uri.clone(), offset: 0 }]
}

/// Leave the current screen. An artist page goes back into the cache.
fn park_view(state: &mut AppState) {
    let View::Artist(page) = std::mem::take(&mut state.view) else { return };
    if state.artist_pages.len() >= ARTIST_PAGES_CAP && !state.artist_pages.contains_key(&page.uri) {
        let oldest = state.artist_pages.iter().min_by_key(|(_, p)| p.fetched_at()).map(|(u, _)| u.clone());
        if let Some(uri) = oldest {
            state.artist_pages.remove(&uri);
        }
    }
    state.artist_pages.insert(page.uri.clone(), page);
}

/// The artist page `uri`, on screen or cached.
fn artist_page_mut<'a>(state: &'a mut AppState, uri: &str) -> Option<&'a mut ArtistPage> {
    match &mut state.view {
        View::Artist(page) if page.uri == uri => Some(page),
        _ => state.artist_pages.get_mut(uri),
    }
}

/// Keep the artist page cursor on a row that exists as rows come and go.
fn clamp_artist_cursor(state: &mut AppState) {
    if let View::Artist(page) = &mut state.view {
        let n = page.choices().len();
        page.selected = page.selected.min(n.saturating_sub(1));
    }
}

/// The artist page's uri, and its selected release's uri and track count.
fn selected_release(state: &AppState) -> Option<(Uri, Uri, u32)> {
    let View::Artist(page) = &state.view else { return None };
    let r = page.releases.items.get(*page.choices().get(page.selected)?)?;
    Some((page.uri.clone(), r.uri.clone(), r.track_count))
}

/// Enter on an artist page: open the release's track list, remembering the
/// page for Esc. A one-track release has nothing to browse, so it plays.
fn activate_artist_row(state: &mut AppState) -> Vec<Effect> {
    let Some((artist, uri, tracks)) = selected_release(state) else { return vec![] };
    if tracks == 1 {
        return play_artist_release(state);
    }
    state.back.push(artist);
    open_list(state, uri)
}

/// Ctrl+Enter on an artist page: play the release from track 1, with it as
/// the queue, without opening it. From the track cache when it's there (no
/// call); else one call, and it plays when the tracks arrive. A newer pick
/// meanwhile replaces it.
fn play_artist_release(state: &mut AppState) -> Vec<Effect> {
    let Some((_, uri, _)) = selected_release(state) else { return vec![] };
    if let Some(hit) = state.track_cache.fresh(&uri).filter(|h| !h.items.is_empty()).cloned() {
        let list = Paged { items: hit.items, total: hit.total, selected: 0, loading: false };
        return play_album(state, uri, list);
    }
    if state.pending_album.as_deref() == Some(uri.as_str()) {
        return vec![]; // already on its way
    }
    state.pending_album = Some(uri.clone());
    vec![Effect::FetchTracks { context: uri, offset: 0 }]
}

/// Switch the track list to `uri`: from the cache when it's fresh (instant,
/// cursor where it was left), otherwise fetched.
fn open_context(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    // Already on its way: opening it again mustn't fetch it twice.
    if state.active_context.as_deref() == Some(uri.as_str()) && state.tracks.loading && state.tracks.items.is_empty() {
        return vec![];
    }
    remember(state, false);
    state.active_context = Some(uri.clone());
    if let Some(hit) = state.track_cache.fresh(&uri).cloned() {
        state.tracks = Paged { items: hit.items, total: hit.total, selected: hit.selected, loading: false };
        state.tracks_duration = hit.duration;
        return vec![];
    }
    state.tracks = Paged::default();
    state.tracks.loading = true;
    state.tracks_duration = Duration::ZERO;
    // Being fetched to play (Ctrl+Enter): that reply fills the list too.
    if state.pending_album.as_deref() == Some(uri.as_str()) {
        return vec![];
    }
    vec![Effect::FetchTracks { context: uri, offset: 0 }]
}

/// Save the current track list (and its cursor) to the cache. Search results
/// are a throwaway context and aren't kept.
fn remember(state: &mut AppState, fetched_now: bool) {
    let Some(uri) = state.active_context.as_deref() else { return };
    if uri.starts_with("spotui:") && uri != model::LIKED_URI || state.tracks.items.is_empty() {
        return;
    }
    state.track_cache.put(uri, &state.tracks, state.tracks_duration, fetched_now);
}

fn request_more_tracks(state: &mut AppState) -> Vec<Effect> {
    if state.tracks.has_more() && !state.tracks.loading {
        if let Some(ctx) = state.active_context.clone() {
            state.tracks.loading = true;
            return vec![Effect::FetchTracks { context: ctx, offset: state.tracks.items.len() as u32 }];
        }
    }
    vec![]
}

fn search_edit(state: &mut AppState, f: impl FnOnce(&mut String)) -> Vec<Effect> {
    if let Overlay::Search { query, .. } = &mut state.overlay {
        let before = search_terms(query);
        f(query);
        let terms = search_terms(query);
        // Spacing alone isn't a new query: keep its results (or its pending send).
        if terms == before {
            return vec![];
        }
        let due = terms.len() >= 2;
        clear_search_results(state);
        state.search_due = due.then(|| Instant::now() + SEARCH_IDLE);
    }
    vec![]
}

/// A new query (or category) is its own call: nothing of the last one stays.
fn clear_search_results(state: &mut AppState) {
    if let Overlay::Search { results, selected, total, fetched, loading_more, .. } = &mut state.overlay {
        *selected = 0;
        *total = 0;
        *fetched = 0;
        *loading_more = false;
        *results = Loadable::NotLoaded;
    }
}

/// The search box's query, once typing has paused (`search_due` has passed).
fn due_search(state: &mut AppState) -> Vec<Effect> {
    if state.search_due.is_none_or(|due| Instant::now() < due) {
        return vec![];
    }
    send_search(state)
}

/// Send the pending query now: the results show as loading only from here.
fn send_search(state: &mut AppState) -> Vec<Effect> {
    state.search_due = None;
    clear_search_results(state);
    match &mut state.overlay {
        Overlay::Search { query, category, results, .. } if search_terms(query).len() >= 2 => {
            *results = Loadable::Loading;
            vec![Effect::Search { query: search_terms(query), cat: *category, offset: 0 }]
        }
        _ => vec![],
    }
}

/// The query as Spotify gets it: words split by single spaces, so spacing
/// alone never makes a new query (or a new cache key).
fn search_terms(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn submit_command(state: &mut AppState) -> Vec<Effect> {
    let Overlay::Command { input } = &state.overlay else {
        return vec![];
    };
    let line = input.trim().to_string();
    state.overlay = Overlay::None;
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        return vec![];
    }
    match parts[0] {
        "new" if parts.len() > 1 => {
            let name = parts[1..].join(" ");
            vec![Effect::CreatePlaylist { name }]
        }
        "vol" | "volume" if parts.len() > 1 => {
            if let Ok(v) = parts[1].parse::<u8>() {
                state.playback.volume = v.min(100);
                vec![Effect::SetVolume(state.playback.volume)]
            } else {
                vec![]
            }
        }
        "play" => {
            state.playback.is_playing = true;
            state.last_sync = Instant::now();
            vec![Effect::Resume]
        }
        "pause" => {
            state.playback.is_playing = false;
            state.playback.progress = state.display_progress();
            state.last_sync = Instant::now();
            vec![Effect::Pause]
        }
        "shuffle" => {
            state.playback.shuffle = !state.playback.shuffle;
            if state.playback.shuffle {
                rebuild_shuffle_order(state);
            } else {
                state.shuffle_order.clear();
                state.shuffle_cursor = 0;
            }
            vec![]
        }
        "repeat" => {
            state.playback.repeat = state.playback.repeat.cycle();
            vec![]
        }
        "quit" | "q" => {
            state.should_quit = true;
            vec![]
        }
        _ => vec![],
    }
}

/// Initial load fired once at startup — lazy per section.
pub fn bootstrap_effects(initial_context: Option<String>) -> Vec<Effect> {
    // Only playlists are shown in the library pane, so that's all we fetch.
    let mut effects = vec![Effect::FetchPlaylists { offset: 0 }];
    if let Some(ctx) = initial_context {
        effects.push(Effect::FetchTracks { context: ctx, offset: 0 });
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ports::Page;
    use crate::app::state::LibraryMode;
    use model::Playlist;

    const CTX: &str = "spotify:playlist:ctx";

    fn track(i: usize) -> Track {
        Track {
            uri: format!("spotify:track:{i}"),
            title: format!("t{i}"),
            artists: vec![],
            artist_uri: None,
            album: String::new(),
            duration: Duration::from_secs(180),
            cover_url: None,
        }
    }

    fn page<T>(items: Vec<T>, total: u32) -> Page<T> {
        Page { items, offset: 0, total }
    }

    fn page_at<T>(items: Vec<T>, total: u32, offset: u32) -> Page<T> {
        Page { items, offset, total }
    }

    /// `loaded` tracks of `total` in CTX, shown and queued, playing index
    /// `playing`, paused at 0s.
    fn state_with(loaded: usize, total: u32, playing: usize) -> AppState {
        let mut s = AppState::new();
        s.active_context = Some(CTX.into());
        s.tracks.absorb(page((0..loaded).map(track).collect(), total));
        s.playing_context = Some(CTX.into());
        s.play_queue.absorb(page((0..loaded).map(track).collect(), total));
        s.playback.track = Some(track(playing));
        s
    }

    fn played(effects: &[Effect]) -> Option<&str> {
        effects.iter().find_map(|e| match e {
            Effect::Play { track, .. } => Some(track.as_str()),
            _ => None,
        })
    }

    fn fetched_tracks_at(effects: &[Effect]) -> Option<u32> {
        effects.iter().find_map(|e| match e {
            Effect::FetchTracks { offset, .. } => Some(*offset),
            _ => None,
        })
    }

    #[test]
    fn advance_plays_next_track() {
        let mut s = state_with(3, 3, 0);
        let fx = reduce(&mut s, Action::TrackEnded);
        assert_eq!(played(&fx), Some("spotify:track:1"));
    }

    #[test]
    fn advance_stops_at_end_with_repeat_off() {
        let mut s = state_with(3, 3, 2);
        s.playback.is_playing = true;
        let fx = reduce(&mut s, Action::TrackEnded);
        assert!(fx.is_empty());
        assert!(!s.playback.is_playing);
    }

    #[test]
    fn advance_replays_with_repeat_track() {
        let mut s = state_with(3, 3, 1);
        s.playback.repeat = RepeatMode::Track;
        let fx = reduce(&mut s, Action::TrackEnded);
        assert_eq!(played(&fx), Some("spotify:track:1"));
    }

    #[test]
    fn advance_wraps_with_repeat_context() {
        let mut s = state_with(3, 3, 2);
        s.playback.repeat = RepeatMode::Context;
        let fx = reduce(&mut s, Action::TrackEnded);
        assert_eq!(played(&fx), Some("spotify:track:0"));
    }

    #[test]
    fn advance_across_page_boundary_fetches_then_plays() {
        let mut s = state_with(3, 5, 2);
        let fx = reduce(&mut s, Action::TrackEnded);
        assert_eq!(fetched_tracks_at(&fx), Some(3));
        assert!(s.pending_advance);

        let fx = reduce(&mut s, Action::LoadedTracks(CTX.into(), page_at(vec![track(3), track(4)], 5, 3)));
        assert_eq!(played(&fx), Some("spotify:track:3"));
        assert!(!s.pending_advance);
    }

    #[test]
    fn previous_goes_back_in_one_press_even_mid_track() {
        let mut s = state_with(3, 3, 1);
        s.playback.progress = Duration::from_secs(90);
        let fx = reduce(&mut s, Action::Previous);
        assert_eq!(played(&fx), Some("spotify:track:0"));
    }

    #[test]
    fn previous_on_first_track_does_nothing() {
        let mut s = state_with(3, 3, 0);
        s.playback.progress = Duration::from_secs(30);
        let fx = reduce(&mut s, Action::Previous);
        assert!(fx.is_empty());
        assert_eq!(s.playback.progress, Duration::from_secs(30));
    }

    #[test]
    fn closing_a_failed_search_clears_its_error() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        reduce(&mut s, Action::PortFailed("Invalid limit".into()));
        assert!(s.last_error.is_some());
        reduce(&mut s, Action::CloseSearch);
        assert!(s.last_error.is_none());
    }

    #[test]
    fn blank_error_gets_readable_text() {
        let mut s = AppState::new();
        reduce(&mut s, Action::PortFailed("  ".into()));
        assert!(s.last_error.as_deref().is_some_and(|m| !m.trim().is_empty()));
    }

    #[test]
    fn errors_expire_on_tick() {
        let mut s = AppState::new();
        reduce(&mut s, Action::PortFailed("boom".into()));
        reduce(&mut s, Action::Tick);
        assert!(s.last_error.is_some());
        s.error_at = Instant::now() - ERROR_TTL;
        reduce(&mut s, Action::Tick);
        assert!(s.last_error.is_none());
    }

    #[test]
    fn previous_goes_back_at_track_start() {
        let mut s = state_with(3, 3, 1);
        s.playback.progress = Duration::from_secs(2);
        let fx = reduce(&mut s, Action::Previous);
        assert_eq!(played(&fx), Some("spotify:track:0"));
    }

    #[test]
    fn shuffle_order_is_a_permutation_with_current_first() {
        let mut s = state_with(20, 20, 7);
        reduce(&mut s, Action::ToggleShuffle);
        assert_eq!(s.shuffle_order[0], 7);
        let mut sorted = s.shuffle_order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn shuffle_advance_follows_order() {
        let mut s = state_with(10, 10, 0);
        reduce(&mut s, Action::ToggleShuffle);
        let expected = format!("spotify:track:{}", s.shuffle_order[1]);
        let fx = reduce(&mut s, Action::TrackEnded);
        assert_eq!(played(&fx), Some(expected.as_str()));
    }

    #[test]
    fn shuffle_next_follows_order() {
        let mut s = state_with(10, 10, 0);
        reduce(&mut s, Action::ToggleShuffle);
        for i in 1..4 {
            let expected = format!("spotify:track:{}", s.shuffle_order[i]);
            let fx = reduce(&mut s, Action::Next);
            assert_eq!(played(&fx), Some(expected.as_str()), "press {i}");
        }
    }

    #[test]
    fn shuffle_previous_returns_to_the_song_heard_before() {
        let mut s = state_with(10, 10, 0);
        reduce(&mut s, Action::ToggleShuffle);
        let heard = |i: usize, s: &AppState| format!("spotify:track:{}", s.shuffle_order[i]);
        reduce(&mut s, Action::Next);
        reduce(&mut s, Action::Next);
        let fx = reduce(&mut s, Action::Previous);
        assert_eq!(played(&fx), Some(heard(1, &s).as_str()));
        let fx = reduce(&mut s, Action::Previous);
        assert_eq!(played(&fx), Some(heard(0, &s).as_str()));
        assert!(played(&reduce(&mut s, Action::Previous)).is_none(), "nothing before the first");
    }

    #[test]
    fn next_up_shows_what_will_really_play() {
        let mut s = state_with(10, 10, 0);
        let first = |s: &AppState| s.queue.first().map(|t| t.uri.clone());
        reduce(&mut s, Action::ToggleShuffle);
        let shuffled = format!("spotify:track:{}", s.shuffle_order[1]);
        assert_eq!(first(&s).as_deref(), Some(shuffled.as_str()), "shuffle order");
        let fx = reduce(&mut s, Action::Next);
        assert_eq!(played(&fx), Some(shuffled.as_str()), "and that's what Next plays");

        let after = format!("spotify:track:{}", s.shuffle_order[2]);
        reduce(&mut s, Action::CycleRepeat); // all
        reduce(&mut s, Action::CycleRepeat); // one
        assert_eq!(first(&s).as_deref(), Some(after.as_str()), "repeat one still names where n goes");
    }

    #[test]
    fn repeat_all_shows_the_list_starting_over_at_its_end() {
        let mut s = state_with(3, 3, 2);
        reduce(&mut s, Action::CycleRepeat);
        assert_eq!(s.queue.first().map(|t| t.uri.as_str()), Some("spotify:track:0"));
    }

    #[test]
    fn stale_tracks_page_is_ignored() {
        let mut s = state_with(3, 3, 0);
        reduce(&mut s, Action::LoadedTracks("spotify:playlist:other".into(), page(vec![track(9)], 1)));
        assert_eq!(s.tracks.items.len(), 3);
    }

    #[test]
    fn stale_tracks_page_is_ignored_during_pending_advance() {
        let mut s = state_with(3, 5, 2);
        reduce(&mut s, Action::TrackEnded);
        assert!(s.pending_advance);
        s.active_context = Some("spotify:playlist:other".into());
        s.tracks = Default::default();
        let fx = reduce(&mut s, Action::LoadedTracks(CTX.into(), page_at(vec![track(3), track(4)], 5, 3)));
        assert!(s.tracks.items.is_empty(), "the page belongs to the queue, not the list on screen");
        assert_eq!(played(&fx), Some("spotify:track:3"));
    }

    #[test]
    fn playback_stops_after_three_tracks_fail_in_a_row() {
        let mut s = state_with(5, 5, 0);
        s.playback.is_playing = true;
        let failed = || Action::PlaybackFailed("track unavailable".into());
        assert_eq!(played(&reduce(&mut s, failed())), Some("spotify:track:1"));
        assert_eq!(played(&reduce(&mut s, failed())), Some("spotify:track:2"));
        assert!(reduce(&mut s, failed()).is_empty(), "third failure stops");
        assert!(!s.playback.is_playing);
        assert!(s.last_error.as_deref().is_some_and(|e| e.contains("connection")));
    }

    fn reloaded(effects: &[Effect]) -> Option<(&str, u32, bool)> {
        effects.iter().find_map(|e| match e {
            Effect::Play { track, position_ms, paused, .. } => Some((track.as_str(), *position_ms, *paused)),
            _ => None,
        })
    }

    #[test]
    fn a_dropped_stream_resumes_the_track_where_it_stopped() {
        let mut s = state_with(5, 5, 2);
        s.playback.is_playing = true;
        s.playback.progress = Duration::from_secs(42);
        s.last_sync = Instant::now();
        reduce(&mut s, Action::Connection(Connection::Reconnecting));
        assert!(!s.playback.is_playing, "the bar holds still while down");
        let held = s.playback.progress;
        let fx = reduce(&mut s, Action::Connection(Connection::Online));
        assert_eq!(reloaded(&fx), Some(("spotify:track:2", held.as_millis() as u32, false)));
        assert!(s.playback.is_playing);
    }

    #[test]
    fn a_paused_track_reloads_paused_after_a_drop() {
        let mut s = state_with(5, 5, 2);
        s.playback.progress = Duration::from_secs(10);
        reduce(&mut s, Action::Connection(Connection::Reconnecting));
        reduce(&mut s, Action::Connection(Connection::Offline("no network".into())));
        let fx = reduce(&mut s, Action::Connection(Connection::Online));
        assert_eq!(reloaded(&fx), Some(("spotify:track:2", 10_000, true)));
        assert!(!s.playback.is_playing);
    }

    #[test]
    fn a_track_started_while_offline_plays_once_reconnected() {
        let mut s = state_with(5, 5, 0);
        reduce(&mut s, Action::Connection(Connection::Offline("no network".into())));
        assert!(played(&reduce(&mut s, Action::Next)).is_none(), "nothing to play on");
        let fx = reduce(&mut s, Action::Connection(Connection::Online));
        assert_eq!(reloaded(&fx), Some(("spotify:track:1", 0, false)));
    }

    #[test]
    fn failures_while_offline_dont_skip() {
        let mut s = state_with(5, 5, 0);
        reduce(&mut s, Action::Connection(Connection::Reconnecting));
        let fx = reduce(&mut s, Action::PlaybackFailed("track unavailable".into()));
        assert!(fx.is_empty());
        assert_eq!(s.playback.track.as_ref().map(|t| t.uri.as_str()), Some("spotify:track:0"));
    }

    #[test]
    fn r_asks_the_player_for_a_fresh_connection() {
        let mut s = AppState::new();
        assert!(matches!(reduce(&mut s, Action::Reconnect)[..], [Effect::Reconnect]));
    }

    #[test]
    fn a_finished_track_resets_the_failure_count() {
        let mut s = state_with(6, 6, 0);
        let failed = || Action::PlaybackFailed("track unavailable".into());
        reduce(&mut s, failed());
        reduce(&mut s, failed());
        reduce(&mut s, Action::TrackEnded);
        assert!(played(&reduce(&mut s, failed())).is_some(), "count started over");
    }

    #[test]
    fn g_shows_the_playing_list_from_the_queue_without_calls() {
        let mut s = state_with(5, 5, 3);
        s.playlists.absorb(page(vec![playlist(CTX)], 1));
        s.active_context = Some("spotify:playlist:other".into());
        s.tracks = Paged { items: vec![track(9)], total: 1, selected: 0, loading: false };
        s.focus = Pane::Library;

        let fx = reduce(&mut s, Action::GoToPlaying);
        assert!(fx.is_empty(), "{fx:?}");
        assert_eq!(s.active_context.as_deref(), Some(CTX));
        assert_eq!(s.tracks.items.len(), 5);
        assert_eq!(s.tracks.selected, 3, "cursor on the playing song");
        assert_eq!(s.focus, Pane::Tracks);
    }

    #[test]
    fn playing_saves_where_it_plays_from() {
        let mut s = state_with(3, 3, 0);
        s.playlists.absorb(page(vec![playlist(CTX)], 1));
        s.focus = Pane::Tracks;
        s.tracks.selected = 1;
        reduce(&mut s, Action::ActivateSelection);
        assert!(s.playing_name.is_some());
        assert_eq!(s.playing_name, s.context_name(CTX));
    }

    #[test]
    fn opening_an_item_moves_the_keys_to_it() {
        let mut s = AppState::new();
        s.playlists.absorb(page(vec![playlist("spotify:playlist:p")], 1));
        s.focus = Pane::Library;
        reduce(&mut s, Action::ActivateSelection);
        assert_eq!(s.focus, Pane::Tracks, "a playlist");

        s.artists.absorb(page(vec![artist(ARTIST)], 1));
        s.lib_mode = LibraryMode::Artists;
        s.focus = Pane::Library;
        reduce(&mut s, Action::ActivateSelection);
        assert!(matches!(s.view, View::Artist(_)));
        assert_eq!(s.focus, Pane::Tracks, "an artist page");
    }

    #[test]
    fn g_with_nothing_playing_does_nothing() {
        let mut s = AppState::new();
        assert!(reduce(&mut s, Action::GoToPlaying).is_empty());
        assert!(s.active_context.is_none());
    }

    #[test]
    fn browsing_another_list_keeps_playing_the_queue() {
        let other = "spotify:playlist:other";
        let mut s = state_with(3, 3, 0);
        s.playlists.absorb(page(vec![playlist(other)], 1));
        s.focus = Pane::Library;
        reduce(&mut s, Action::ActivateSelection);
        reduce(&mut s, Action::LoadedTracks(other.into(), page(vec![track(10), track(11)], 2)));
        assert_eq!(s.tracks.items.len(), 2, "the other list is on screen");

        assert_eq!(played(&reduce(&mut s, Action::TrackEnded)), Some("spotify:track:1"));
        assert_eq!(played(&reduce(&mut s, Action::Next)), Some("spotify:track:2"));
        assert_eq!(played(&reduce(&mut s, Action::Previous)), Some("spotify:track:1"));
    }

    #[test]
    fn playing_from_a_list_makes_it_the_queue() {
        let other = "spotify:playlist:other";
        let mut s = state_with(3, 3, 0);
        s.active_context = Some(other.into());
        s.tracks = Default::default();
        s.tracks.absorb(page(vec![track(10), track(11)], 2));
        s.focus = Pane::Tracks;
        reduce(&mut s, Action::ActivateSelection);
        assert_eq!(s.playing_context.as_deref(), Some(other));
        assert_eq!(played(&reduce(&mut s, Action::TrackEnded)), Some("spotify:track:11"));
    }

    #[test]
    fn search_result_for_other_category_is_ignored() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        reduce(&mut s, loaded_search("ab", model::SearchCategory::Artists, 0, model::SearchResults::Artists(vec![]), 0));
        let Overlay::Search { results, .. } = &s.overlay else { panic!("search closed") };
        assert!(matches!(results, Loadable::Loading));
    }

    fn loaded_search(q: &str, cat: model::SearchCategory, offset: u32, results: model::SearchResults, total: u32) -> Action {
        Action::LoadedSearch { query: q.into(), cat, offset, page: crate::app::ports::SearchPage { results, total } }
    }

    fn search_for(s: &mut AppState, q: &str) {
        reduce(s, Action::OpenSearch);
        for c in q.chars() {
            reduce(s, Action::SearchInput(c));
        }
        reduce(s, Action::ActivateSelection);
    }

    fn songs(range: std::ops::Range<usize>) -> model::SearchResults {
        model::SearchResults::Tracks(range.map(track).collect())
    }

    fn search_len(s: &AppState) -> usize {
        match &s.overlay {
            Overlay::Search { results: Loadable::Loaded(r), .. } => r.len(),
            _ => 0,
        }
    }

    #[test]
    fn a_typed_query_costs_one_search_once_typing_pauses() {
        let mut s = AppState::new();
        reduce(&mut s, Action::OpenSearch);
        let typed: Vec<Effect> = "bohemian".chars().flat_map(|c| reduce(&mut s, Action::SearchInput(c))).collect();
        assert!(typed.is_empty(), "no call per key");
        let Overlay::Search { results, .. } = &s.overlay else { panic!("search closed") };
        assert!(matches!(results, Loadable::NotLoaded), "not 'searching…' before anything is sent");
        assert!(reduce(&mut s, Action::Tick).is_empty(), "still typing");

        s.search_due = Some(Instant::now() - Duration::from_millis(1));
        let searches = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Search { .. })).count();
        let fx = reduce(&mut s, Action::Tick);
        assert_eq!(searches(&fx), 1);
        assert!(matches!(fx.as_slice(), [Effect::Search { query, offset: 0, .. }] if query == "bohemian"));
        assert_eq!(searches(&reduce(&mut s, Action::Tick)), 0, "sent once");
    }

    #[test]
    fn a_new_query_starts_from_no_results() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 25));
        reduce(&mut s, Action::SearchInput('c'));
        assert_eq!(search_len(&s), 0, "typed: old results gone");

        search_for(&mut s, "ab");
        reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 25));
        reduce(&mut s, Action::SearchCategory(model::SearchCategory::Artists));
        assert_eq!(search_len(&s), 0, "other category: old results gone");
    }

    #[test]
    fn spacing_alone_is_not_a_new_query() {
        let mut s = AppState::new();
        search_for(&mut s, "bohemian");
        reduce(&mut s, loaded_search("bohemian", model::SearchCategory::Songs, 0, songs(0..10), 25));
        for a in [Action::SearchInput(' '), Action::SearchInput(' '), Action::SearchBackspace] {
            assert!(reduce(&mut s, a).is_empty());
            assert_eq!(search_len(&s), 10, "results kept");
            assert!(s.search_due.is_none(), "nothing queued");
        }

        // Extra spaces between words: sent (and matched) as single ones.
        search_for(&mut s, "bohemian  rhapsody ");
        s.search_due = Some(Instant::now() - Duration::from_millis(1));
        let fx = reduce(&mut s, Action::Tick);
        assert!(matches!(fx.as_slice(), [Effect::Search { query, .. }] if query == "bohemian rhapsody"));
        reduce(&mut s, loaded_search("bohemian rhapsody", model::SearchCategory::Songs, 0, songs(0..10), 25));
        assert_eq!(search_len(&s), 10, "reply matches the spaced query");
    }

    #[test]
    fn erasing_searches_what_is_left_once_it_pauses() {
        let mut s = AppState::new();
        search_for(&mut s, "bohemian");
        let erased: Vec<Effect> = (0..3).flat_map(|_| reduce(&mut s, Action::SearchBackspace)).collect();
        assert!(erased.is_empty(), "no call per key");
        s.search_due = Some(Instant::now() - Duration::from_millis(1));
        let fx = reduce(&mut s, Action::Tick);
        assert!(matches!(fx.as_slice(), [Effect::Search { query, .. }] if query == "bohem"));

        (0..4).for_each(|_| {
            reduce(&mut s, Action::SearchBackspace);
        });
        assert!(s.search_due.is_none(), "under 2 chars: nothing queued");
    }

    #[test]
    fn search_result_for_an_older_query_is_ignored() {
        let mut s = AppState::new();
        search_for(&mut s, "radio");
        reduce(&mut s, loaded_search("ra", model::SearchCategory::Songs, 0, songs(0..10), 40));
        assert_eq!(search_len(&s), 0);
    }

    #[test]
    fn search_pages_in_near_the_end_and_appends() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 25));

        let fx = reduce(&mut s, Action::MoveSelection(7));
        assert!(matches!(fx.as_slice(), [Effect::Search { offset: 10, .. }]));
        // Already loading: no duplicate request.
        assert!(reduce(&mut s, Action::MoveSelection(1)).is_empty());

        reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 10, songs(10..20), 25));
        assert_eq!(search_len(&s), 20);
        let Overlay::Search { selected, .. } = &s.overlay else { panic!("search closed") };
        assert_eq!(*selected, 8);
    }

    fn named_songs(names: &[&str]) -> model::SearchResults {
        model::SearchResults::Tracks(
            names.iter().enumerate().map(|(i, n)| Track { title: (*n).into(), ..track(i + 100) }).collect(),
        )
    }

    #[test]
    fn search_drops_repeats_but_pages_by_raw_count() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        // "One" twice in the first page (two releases of the same song).
        let fx = reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, named_songs(&["One", "Two", "one", "Three", "Four", "5", "6", "7"]), 20));
        assert!(fx.is_empty());
        assert_eq!(search_len(&s), 7);

        // The next page's offset is the raw count (8), not the 7 listed.
        let fx = reduce(&mut s, Action::MoveSelection(4));
        assert!(matches!(fx.as_slice(), [Effect::Search { offset: 8, .. }]));
        reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 8, named_songs(&["Four", "Five", "Six"]), 20));
        assert_eq!(search_len(&s), 9);
    }

    #[test]
    fn search_page_of_only_repeats_fetches_the_next() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        // Only 2 results listed: already near the end, so the next page loads at once.
        let fx = reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, named_songs(&["One", "Two"]), 20));
        assert!(matches!(fx.as_slice(), [Effect::Search { offset: 2, .. }]));
        // That page is all repeats: nothing new to show, so keep going.
        let fx = reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 2, named_songs(&["One", "Two"]), 20));
        assert_eq!(search_len(&s), 2);
        assert!(matches!(fx.as_slice(), [Effect::Search { offset: 4, .. }]));
    }

    #[test]
    fn search_stops_paging_at_total() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 10));
        assert!(reduce(&mut s, Action::MoveSelection(9)).is_empty());
    }

    #[test]
    fn tracks_page_in_near_end() {
        let mut s = state_with(50, 120, 0);
        s.focus = Pane::Tracks;
        s.tracks.selected = 39;
        let fx = reduce(&mut s, Action::MoveSelection(1));
        assert_eq!(fetched_tracks_at(&fx), Some(50));
        assert!(s.tracks.loading);
    }

    fn paged_tracks(loaded: usize, total: u32) -> AppState {
        let mut s = state_with(loaded, total, 0);
        s.focus = Pane::Tracks;
        s
    }

    #[test]
    fn top_is_a_hard_stop_while_more_can_load() {
        let mut s = paged_tracks(50, 120);
        reduce(&mut s, Action::MoveSelection(-1));
        assert_eq!(s.tracks.selected, 0);
    }

    #[test]
    fn bottom_is_a_hard_stop_while_more_can_load() {
        let mut s = paged_tracks(50, 120);
        s.tracks.selected = 49;
        s.tracks.loading = true;
        reduce(&mut s, Action::MoveSelection(1));
        assert_eq!(s.tracks.selected, 49);
    }

    #[test]
    fn wraps_both_ways_once_fully_loaded() {
        let mut s = paged_tracks(5, 5);
        reduce(&mut s, Action::MoveSelection(-1));
        assert_eq!(s.tracks.selected, 4);
        reduce(&mut s, Action::MoveSelection(1));
        assert_eq!(s.tracks.selected, 0);
    }

    #[test]
    fn search_top_is_a_hard_stop_while_more_can_load() {
        let mut s = AppState::new();
        search_for(&mut s, "ab");
        reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 25));
        reduce(&mut s, Action::MoveSelection(-1));
        let Overlay::Search { selected, .. } = &s.overlay else { panic!("search closed") };
        assert_eq!(*selected, 0);
    }

    #[test]
    fn artists_page_in_by_cursor() {
        let mut s = AppState::new();
        let items = (0..50).map(|i| artist(&format!("spotify:artist:a{i}"))).collect();
        s.artists.absorb(page(items, 80));
        s.focus = Pane::Library;
        s.lib_mode = LibraryMode::Artists;
        s.artists.selected = 39;
        let fx = reduce(&mut s, Action::MoveSelection(1));
        assert!(matches!(fx.as_slice(), [Effect::FetchArtists { after: Some(a) }] if a == "spotify:artist:a49"));
    }

    fn playlist(uri: &str) -> Playlist {
        Playlist { uri: uri.into(), name: String::new(), track_count: 0 }
    }

    fn artist(uri: &str) -> model::Artist {
        model::Artist { uri: uri.into(), name: "X".into() }
    }

    fn lengths(total: u32, fetched: u32, secs: u64) -> Option<LengthPage> {
        Some(LengthPage { total, fetched, length: Duration::from_secs(secs) })
    }

    #[test]
    fn background_starts_on_tick_one_job_at_a_time() {
        let mut s = AppState::new();
        assert!(reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a"), playlist("b")], 2))).is_empty());
        let fx = reduce(&mut s, Action::Tick);
        assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, offset: 0 }] if uri == "a"));
        assert!(fx[0].is_background());
        assert!(reduce(&mut s, Action::Tick).is_empty(), "one job at a time");
    }

    #[test]
    fn playlist_length_pages_through_then_caches() {
        let mut s = AppState::new();
        reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a"), playlist("b")], 2)));
        reduce(&mut s, Action::Tick);
        let fx = reduce(&mut s, Action::LoadedPlaylistLengths { uri: "a".into(), offset: 0, page: lengths(150, 100, 1000) });
        assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, offset: 100 }] if uri == "a"));
        let fx = reduce(&mut s, Action::LoadedPlaylistLengths { uri: "a".into(), offset: 100, page: lengths(150, 50, 500) });
        assert_eq!(s.playlists.items[0].track_count, 150);
        assert_eq!(s.playlist_lengths.get("a"), Some(&Some(Duration::from_secs(1500))));
        assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, offset: 0 }] if uri == "b"));

        // A failure is cached too, so it isn't retried until it goes stale.
        reduce(&mut s, Action::LoadedPlaylistLengths { uri: "b".into(), offset: 0, page: None });
        assert!(reduce(&mut s, Action::Tick).is_empty());
        s.playlist_lengths.age("b", Duration::from_secs(25 * 3600));
        assert!(matches!(reduce(&mut s, Action::Tick).as_slice(), [Effect::FetchPlaylistLengths { uri, .. }] if uri == "b"));
    }

    #[test]
    fn very_long_playlists_skip_the_length() {
        let mut s = AppState::new();
        reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a")], 1)));
        reduce(&mut s, Action::Tick);
        let fx = reduce(&mut s, Action::LoadedPlaylistLengths { uri: "a".into(), offset: 0, page: lengths(5000, 100, 1000) });
        assert!(fx.is_empty());
        assert_eq!(s.playlists.items[0].track_count, 5000);
        assert_eq!(s.playlist_lengths.get("a"), Some(&None));
    }

    #[test]
    fn background_works_near_the_cursor_only() {
        let mut s = AppState::new();
        let items = (0..100).map(|i| playlist(&format!("p{i}"))).collect();
        s.playlists.absorb(page(items, 100));
        s.playlists.selected = 60;
        assert!(matches!(reduce(&mut s, Action::Tick).as_slice(), [Effect::FetchPlaylistLengths { uri, .. }] if uri == "p60"));
        // With the rows around the cursor cached, the rest of the list is left alone.
        for i in 35..=85 {
            s.playlist_lengths.put(&format!("p{i}"), None);
        }
        s.background = None;
        assert!(reduce(&mut s, Action::Tick).is_empty());
    }

    #[test]
    fn background_only_works_on_the_list_on_screen() {
        let mut s = AppState::new();
        s.lib_mode = LibraryMode::Artists;
        reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a")], 1)));
        assert!(reduce(&mut s, Action::Tick).is_empty());
    }

    #[test]
    fn repeat_opens_while_loading_cost_one_call() {
        let mut s = library_with(&["spotify:playlist:a"]);
        assert_eq!(open(&mut s, 0).len(), 1);
        assert!(open(&mut s, 0).is_empty(), "list already loading");

        assert_eq!(reduce(&mut s, Action::SetLibraryMode(LibraryMode::Artists)).len(), 1);
        reduce(&mut s, Action::SetLibraryMode(LibraryMode::Albums));
        assert!(reduce(&mut s, Action::SetLibraryMode(LibraryMode::Artists)).is_empty(), "artists already loading");
        assert!(reduce(&mut s, Action::SetLibraryMode(LibraryMode::Albums)).is_empty(), "albums already loading");
    }

    /// Library with playlists A and B (and an album), B's tracks already loaded.
    fn library_with(uris: &[&str]) -> AppState {
        let mut s = AppState::new();
        s.playlists.absorb(page(uris.iter().map(|u| playlist(u)).collect(), uris.len() as u32));
        s.focus = Pane::Library;
        s
    }

    fn open(s: &mut AppState, index: usize) -> Vec<Effect> {
        s.focus = Pane::Library;
        s.playlists.selected = index;
        reduce(s, Action::ActivateSelection)
    }

    fn load(s: &mut AppState, uri: &str, n: usize) {
        reduce(s, Action::LoadedTracks(uri.into(), page((0..n).map(track).collect(), n as u32)));
    }

    #[test]
    fn reopening_a_list_is_instant_and_keeps_the_cursor() {
        let (a, b) = ("spotify:playlist:a", "spotify:playlist:b");
        let mut s = library_with(&[a, b]);
        assert_eq!(fetched_tracks_at(&open(&mut s, 0)), Some(0));
        load(&mut s, a, 5);
        s.tracks.selected = 3;

        assert_eq!(fetched_tracks_at(&open(&mut s, 1)), Some(0));
        load(&mut s, b, 2);

        // Back to A: no request, same tracks, cursor where it was.
        assert!(open(&mut s, 0).is_empty());
        assert_eq!(s.tracks.items.len(), 5);
        assert_eq!(s.tracks.selected, 3);
        assert_eq!(s.active_context.as_deref(), Some(a));
    }

    #[test]
    fn playlists_go_stale_but_albums_dont() {
        let (pl, al) = ("spotify:playlist:a", "spotify:album:x");
        let mut s = library_with(&[pl, al]);
        open(&mut s, 0);
        load(&mut s, pl, 3);
        open(&mut s, 1);
        load(&mut s, al, 3);
        open(&mut s, 0); // leave the album so it's saved

        let hour = Duration::from_secs(3600);
        s.track_cache.age(pl, hour);
        s.track_cache.age(al, hour);
        assert!(open(&mut s, 1).is_empty(), "album served from cache");
        assert_eq!(fetched_tracks_at(&open(&mut s, 0)), Some(0), "stale playlist refetched");
    }

    #[test]
    fn search_results_are_not_cached() {
        let mut s = AppState::new();
        s.active_context = Some("spotui:search".into());
        load(&mut s, "spotui:search", 3);
        assert!(!s.track_cache.contains("spotui:search"));
    }

    fn release(id: &str, kind: model::ReleaseKind) -> model::Release {
        model::Release { uri: format!("spotify:album:{id}"), name: id.into(), kind, year: Some(2020), track_count: 10, cover_url: None }
    }

    const ARTIST: &str = "spotify:artist:x";

    fn api_calls(fx: &[Effect]) -> Vec<&Effect> {
        fx.iter().filter(|e| !matches!(e, Effect::FetchCover { .. })).collect()
    }

    /// Open the library's artist ARTIST (named "X").
    fn open_from_library(s: &mut AppState) -> Vec<Effect> {
        if s.artists.items.is_empty() {
            s.artists.absorb(page(vec![artist(ARTIST)], 1));
        }
        s.lib_mode = LibraryMode::Artists;
        s.focus = Pane::Library;
        reduce(s, Action::ActivateSelection)
    }

    /// Leave the artist page for a playlist.
    fn open_a_playlist(s: &mut AppState) {
        if s.playlists.items.is_empty() {
            s.playlists.absorb(page(vec![playlist("spotify:playlist:p")], 1));
        }
        s.lib_mode = LibraryMode::Playlists;
        s.focus = Pane::Library;
        reduce(s, Action::ActivateSelection);
    }

    /// An artist page opened from the library, with `releases` of `total` loaded.
    fn on_artist_page(releases: Vec<model::Release>, total: u32) -> AppState {
        let mut s = AppState::new();
        open_from_library(&mut s);
        reduce(&mut s, Action::LoadedReleases(ARTIST.into(), page(releases, total)));
        s
    }

    fn artist_page(s: &AppState) -> &ArtistPage {
        match &s.view {
            View::Artist(p) => p,
            View::Tracks => panic!("not on an artist page"),
        }
    }

    #[test]
    fn opening_an_artist_costs_one_release_call_and_no_profile_call() {
        let mut s = AppState::new();
        let fx = open_from_library(&mut s);
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 0, .. }]), "{fx:?}");
        assert_eq!(artist_page(&s).name, "X", "name from the library row");
        assert!(open_from_library(&mut s).is_empty(), "still loading: no second call");
    }

    #[test]
    fn an_artist_from_search_takes_its_name_from_the_result() {
        let mut s = AppState::new();
        s.overlay = Overlay::Search {
            category: model::SearchCategory::Artists,
            query: "x".into(),
            results: Loadable::Loaded(model::SearchResults::Artists(vec![artist(ARTIST)])),
            selected: 0,
            total: 1,
            fetched: 1,
            loading_more: false,
        };
        let fx = reduce(&mut s, Action::ActivateSelection);
        assert!(matches!(s.overlay, Overlay::None));
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { .. }]), "{fx:?}");
        assert_eq!(artist_page(&s).name, "X");
    }

    #[test]
    fn a_revisited_artist_costs_nothing_until_its_releases_are_a_day_old() {
        let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
        open_a_playlist(&mut s);
        assert!(api_calls(&open_from_library(&mut s)).is_empty());

        open_a_playlist(&mut s);
        s.artist_pages.get_mut(ARTIST).unwrap().age(Duration::from_secs(25 * 60 * 60));
        let fx = open_from_library(&mut s);
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 0, .. }]), "{fx:?}");
        assert_eq!(artist_page(&s).releases.items.len(), 1, "shown while refreshing");
    }

    #[test]
    fn artist_sections_go_albums_singles_compilations() {
        use model::ReleaseKind::*;
        let s = on_artist_page(
            vec![release("c1", Compilation), release("a1", Album), release("s1", Single), release("a2", Album)],
            4,
        );
        let p = artist_page(&s);
        assert_eq!(p.sections(), [(Album, vec![1, 3]), (Single, vec![2]), (Compilation, vec![0])]);
        assert_eq!(p.choices(), [1, 3, 2, 0]);
    }

    #[test]
    fn the_artist_grid_moves_by_rows_keeping_the_column_across_sections() {
        use model::ReleaseKind::*;
        // Albums a0..a4 in rows [a0 a1 a2] [a3 a4]; singles [s0 s1].
        let mut items: Vec<_> = (0..5).map(|i| release(&format!("a{i}"), Album)).collect();
        items.extend((0..2).map(|i| release(&format!("s{i}"), Single)));
        let mut s = on_artist_page(items, 7);
        reduce(&mut s, Action::ArtistColumns(3));
        let at = |s: &AppState| artist_page(s).selected;

        reduce(&mut s, Action::MoveAcross(2));
        assert_eq!(at(&s), 2, "a2");
        reduce(&mut s, Action::MoveSelection(1));
        assert_eq!(at(&s), 4, "a short row takes its last card: a4");
        reduce(&mut s, Action::MoveSelection(1));
        assert_eq!(at(&s), 6, "into singles, same column clamped: s1");
        reduce(&mut s, Action::MoveSelection(-1));
        assert_eq!(at(&s), 4, "back to the albums' last row: a4");
        reduce(&mut s, Action::MoveSelection(-1));
        assert_eq!(at(&s), 1, "a1");
        reduce(&mut s, Action::MoveSelection(-1));
        assert_eq!(at(&s), 6, "fully loaded: wraps to the bottom section");
    }

    #[test]
    fn more_releases_load_from_the_grids_last_row() {
        let first = (0..10).map(|i| release(&format!("a{i}"), model::ReleaseKind::Album)).collect();
        let mut s = on_artist_page(first, 25);
        reduce(&mut s, Action::ArtistColumns(4));
        // Rows [0..4] [4..8] [8 9]: the second row is still clear of the end.
        assert!(api_calls(&reduce(&mut s, Action::MoveSelection(1))).is_empty());
        let fx = reduce(&mut s, Action::MoveSelection(1));
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 10, .. }]), "{fx:?}");
    }

    #[test]
    fn releases_page_in_ten_at_a_time_three_from_the_end() {
        let first = (0..10).map(|i| release(&format!("a{i}"), model::ReleaseKind::Album)).collect();
        let mut s = on_artist_page(first, 25);
        let fx = reduce(&mut s, Action::MoveSelection(6));
        assert!(api_calls(&fx).is_empty(), "four from the end: {fx:?}");
        let fx = reduce(&mut s, Action::MoveSelection(1));
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 10, .. }]), "{fx:?}");
        assert!(reduce(&mut s, Action::MoveSelection(1)).is_empty(), "one page at a time");
    }

    #[test]
    fn enter_on_an_album_opens_it_and_esc_returns_to_the_artist() {
        let a1 = "spotify:album:a1";
        let mut s = on_artist_page(vec![release("a0", model::ReleaseKind::Album), release("a1", model::ReleaseKind::Album)], 2);
        reduce(&mut s, Action::MoveSelection(1));
        let fx = reduce(&mut s, Action::ActivateSelection);
        assert!(matches!(s.view, View::Tracks));
        assert_eq!(s.active_context.as_deref(), Some(a1));
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }] if context == a1), "{fx:?}");
        assert!(s.playing_context.is_none(), "opening doesn't play");

        // Esc: the page from memory, cursor where it was, no call.
        let fx = reduce(&mut s, Action::Back);
        assert!(fx.is_empty(), "{fx:?}");
        assert_eq!(artist_page(&s).selected, 1);
        assert!(reduce(&mut s, Action::Back).is_empty(), "nothing further back");
    }

    #[test]
    fn ctrl_enter_on_an_album_plays_it_from_track_1_in_place() {
        let a1 = "spotify:album:a1";
        let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
        let fx = reduce(&mut s, Action::PlaySelection);
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }] if context == a1), "{fx:?}");
        assert!(reduce(&mut s, Action::PlaySelection).is_empty(), "already on its way");

        let fx = reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
        assert_eq!(played(&fx), Some("spotify:track:1"));
        assert_eq!(s.playing_context.as_deref(), Some(a1));
        assert_eq!(s.play_queue.items.len(), 3);
        assert_eq!(s.playing_name.as_deref(), Some("a1"));
        assert!(matches!(s.view, View::Artist(_)), "stays on the artist page");

        // Again: from the track cache, no call.
        let fx = reduce(&mut s, Action::PlaySelection);
        assert!(!fx.iter().any(|e| matches!(e, Effect::FetchTracks { .. })), "{fx:?}");
        assert_eq!(played(&fx), Some("spotify:track:1"));
    }

    #[test]
    fn opening_an_album_on_its_way_to_play_sends_no_second_call() {
        let a1 = "spotify:album:a1";
        let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
        reduce(&mut s, Action::PlaySelection);
        let fx = reduce(&mut s, Action::ActivateSelection);
        assert!(!fx.iter().any(|e| matches!(e, Effect::FetchTracks { .. })), "{fx:?}");
        let fx = reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
        assert_eq!(played(&fx), Some("spotify:track:1"));
        assert_eq!(s.tracks.items.len(), 3, "the same reply fills the open album");
    }

    #[test]
    fn enter_on_a_one_track_release_plays_it_in_place() {
        let one = model::Release { track_count: 1, ..release("s1", model::ReleaseKind::Single) };
        let mut s = on_artist_page(vec![one], 1);
        let fx = reduce(&mut s, Action::ActivateSelection);
        assert!(matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }] if context == "spotify:album:s1"), "{fx:?}");
        assert!(matches!(s.view, View::Artist(_)), "stays on the artist page");
        assert!(s.back.is_empty());
        assert_eq!(played(&reduce(&mut s, Action::LoadedTracks("spotify:album:s1".into(), page(vec![track(1)], 1)))), Some("spotify:track:1"));
    }

    #[test]
    fn a_newer_pick_replaces_the_album_still_loading() {
        let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album), release("a2", model::ReleaseKind::Album)], 2);
        reduce(&mut s, Action::PlaySelection);
        reduce(&mut s, Action::MoveSelection(1));
        reduce(&mut s, Action::PlaySelection);
        let late = reduce(&mut s, Action::LoadedTracks("spotify:album:a1".into(), page(vec![track(1)], 1)));
        assert_eq!(played(&late), None, "the older pick doesn't play");
        let fx = reduce(&mut s, Action::LoadedTracks("spotify:album:a2".into(), page(vec![track(5)], 1)));
        assert_eq!(played(&fx), Some("spotify:track:5"));
    }

    #[test]
    fn a_failed_album_load_plays_nothing_later() {
        let a1 = "spotify:album:a1";
        let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
        reduce(&mut s, Action::PlaySelection);
        reduce(&mut s, Action::PortFailed("Spotify has paused loading albums".into()));
        assert_eq!(played(&reduce(&mut s, Action::LoadedTracks(a1.into(), page(vec![track(1)], 1)))), None);
    }

    #[test]
    fn the_release_count_fills_the_artist_row() {
        let s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 21);
        assert_eq!(s.release_totals.get(ARTIST), Some(&21));
    }

    #[test]
    fn artist_rows_fill_from_disk_without_calls_and_keep_fresher_info() {
        let mut s = AppState::new();
        s.release_totals.put("spotify:artist:known", 3);
        let fx = reduce(
            &mut s,
            Action::LoadedArtists(page(vec![artist("spotify:artist:known"), artist("spotify:artist:new")], 2)),
        );
        // Only a disk peek, and only for rows without info.
        assert!(matches!(&fx[..], [Effect::PeekReleases { uris }] if uris == &["spotify:artist:new".to_string()]), "{fx:?}");
        reduce(&mut s, Action::PeekedReleases(vec![("spotify:artist:new".into(), 1), ("spotify:artist:known".into(), 9)]));
        assert_eq!(s.release_totals.get("spotify:artist:new"), Some(&1));
        assert_eq!(s.release_totals.get("spotify:artist:known"), Some(&3), "not overwritten");
    }

    #[test]
    fn opening_a_playlist_fills_its_stats() {
        let mut s = AppState::new();
        s.playlists.absorb(page(vec![playlist(CTX)], 1));
        s.active_context = Some(CTX.into());
        reduce(&mut s, Action::LoadedTracks(CTX.into(), page((0..3).map(track).collect(), 3)));
        assert_eq!(s.playlists.items[0].track_count, 3);
        assert_eq!(s.playlist_lengths.get(CTX), Some(&Some(Duration::from_secs(540))));
    }

    #[test]
    fn playlists_page_in_near_end() {
        let mut s = AppState::new();
        let items = (0..50)
            .map(|i| playlist(&format!("p{i}")))
            .collect();
        s.playlists.absorb(page(items, 120));
        s.focus = Pane::Library;
        s.lib_mode = LibraryMode::Playlists;
        s.playlists.selected = 39;
        let fx = reduce(&mut s, Action::MoveSelection(1));
        assert!(fx.iter().any(|e| matches!(e, Effect::FetchPlaylists { offset: 50 })));
    }
}
