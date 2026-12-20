//! The reducer: the only place `AppState` mutates. Pure and synchronous — it
//! takes an Action, updates state, and returns Effects for the runtime to
//! perform. No awaits, no I/O, no framework types.

use std::time::{Duration, Instant};

use super::action::{Action, Effect};
use super::model::{self, Loadable, RepeatMode, Track, Uri};
use super::state::{AppState, Overlay, Pane};

const LOAD_MARGIN: usize = 10;
/// Cap on cached covers (each ~12 KB); cleared wholesale when exceeded.
const COVER_CACHE_CAP: usize = 128;

pub fn reduce(state: &mut AppState, action: Action) -> Vec<Effect> {
    use Action::*;
    match action {
        FocusPane(p) => {
            state.focus = p;
            if p == Pane::Library && state.lib_mode == crate::app::state::LibraryMode::Playlists {
                // keep current mode
            }
            vec![]
        }
        SetLibraryMode(mode) => {
            state.focus = Pane::Library;
            state.lib_mode = mode;
            let need = match mode {
                crate::app::state::LibraryMode::Artists => state.artists.items.is_empty(),
                crate::app::state::LibraryMode::Albums => state.albums.items.is_empty(),
                crate::app::state::LibraryMode::Playlists => false,
            };
            if need {
                return match mode {
                    crate::app::state::LibraryMode::Artists => {
                        state.artists.loading = true;
                        vec![Effect::FetchArtists { offset: 0 }]
                    }
                    crate::app::state::LibraryMode::Albums => {
                        state.albums.loading = true;
                        vec![Effect::FetchAlbums { offset: 0 }]
                    }
                    _ => vec![],
                };
            }
            vec![]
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
        ActivateSelection => activate(state),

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
            vec![Effect::SetShuffle(state.playback.shuffle)]
        }
        CycleRepeat => {
            state.playback.repeat = state.playback.repeat.cycle();
            vec![Effect::SetRepeat(state.playback.repeat)]
        }

        OpenSearch => {
            state.overlay = Overlay::Search {
                query: String::new(),
                category: model::SearchCategory::Songs,
                results: Loadable::NotLoaded,
                selected: 0,
            };
            vec![]
        }
        SearchInput(c) => search_edit(state, |q| q.push(c)),
        SearchBackspace => search_edit(state, |q| {
            q.pop();
        }),
        Action::SearchCategory(cat) => {
            if let Overlay::Search { category, query, results, selected } = &mut state.overlay {
                *category = cat;
                *selected = 0;
                if query.len() >= 2 {
                    *results = Loadable::Loading;
                    return vec![Effect::Search { query: query.clone(), cat }];
                }
            }
            vec![]
        }
        CloseSearch | CloseOverlay => {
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
        LoadedArtists(p) => {
            state.artists.absorb(p);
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
            // Ignore stale pages that arrived after the user switched context.
            if state.active_context.as_deref() != Some(ctx.as_str()) && !state.pending_advance {
                return vec![];
            }
            let was_pending = state.pending_advance;
            state.tracks.absorb(p);
            state.tracks_duration = state.tracks.items.iter().map(|t| t.duration).sum();
            state.last_error = None;
            if state.playback.shuffle {
                rebuild_shuffle_order(state);
            }
            if was_pending {
                state.pending_advance = false;
                return advance(state);
            }
            vec![]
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
        LoadedSearch(cat, results) => {
            if let Overlay::Search { category, query, results: slot, selected, .. } = &mut state.overlay {
                if *category == cat && !query.is_empty() {
                    *selected = 0;
                    *slot = Loadable::Loaded(results);
                }
            }
            vec![]
        }
        TrackEnded => advance(state),
        PlaybackFailed(msg) => {
            state.last_error = Some(format!("playback failed: {msg}"));
            // Unavailable/stopped: skip to the next track instead of stalling.
            if msg.contains("unavailable") || msg.contains("stopped") {
                return advance(state);
            }
            state.playback.is_playing = false;
            state.playback.progress = state.display_progress();
            state.last_sync = Instant::now();
            vec![]
        }
        Tick => vec![],
        PortFailed(msg) => {
            state.tracks.loading = false;
            state.playlists.loading = false;
            if let Overlay::Search { results, .. } = &mut state.overlay {
                if matches!(results, Loadable::Loading) {
                    *results = Loadable::Failed(msg.clone());
                }
            }
            state.last_error = Some(msg);
            vec![]
        }
        Quit => {
            state.should_quit = true;
            vec![]
        }
    }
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
    let mut effects = vec![Effect::Play { context, track: t.uri.clone() }];
    if let Some(e) = want_cover(state, t.cover_url.as_deref()) {
        effects.push(e);
    }
    if let Some(e) = want_cover(state, state.queue.first().and_then(|q| q.cover_url.as_deref())) {
        effects.push(e);
    }
    effects
}

/// Upcoming tracks after the current one, in list order.
fn upcoming(state: &AppState, n: usize) -> Vec<Track> {
    let items = &state.tracks.items;
    let start = state
        .playback
        .track
        .as_ref()
        .and_then(|cur| items.iter().position(|t| t.uri == cur.uri))
        .map(|i| i + 1)
        .unwrap_or(0);
    items.iter().skip(start).take(n).cloned().collect()
}

/// Rebuilds the shuffled index order from the currently loaded tracks.
/// Places the current track (if any) at the front so we don't immediately re-pick it.
fn rebuild_shuffle_order(state: &mut AppState) {
    let len = state.tracks.items.len();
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
        if let Some(pos) = state.tracks.items.iter().position(|t| t.uri == cur.uri) {
            if let Some(idx) = order.iter().position(|&i| i == pos) {
                order.swap(0, idx);
            }
        }
    }
    state.shuffle_order = order;
    state.shuffle_cursor = 0;
}

/// The track `delta` places from the current one.
/// Returns None if we need more tracks from the API.
fn next_track(state: &AppState, delta: i32) -> Option<Track> {
    let items = &state.tracks.items;
    if items.is_empty() {
        return None;
    }

    if state.playback.shuffle && delta > 0 {
        if state.shuffle_order.is_empty() {
            return None;
        }
        let next_idx = state.shuffle_cursor + 1;
        if next_idx < state.shuffle_order.len() {
            let item_idx = state.shuffle_order[next_idx];
            return items.get(item_idx).cloned();
        }
        return None;
    }

    let cur = state.playback.track.as_ref()?;
    let idx = items.iter().position(|t| t.uri == cur.uri)? as i32 + delta;
    if idx < 0 || idx as usize >= items.len() {
        return None;
    }
    items.get(idx as usize).cloned()
}

/// Manual skip (n / p keys).
/// Previous restarts the current track if more than 3s in, otherwise goes to the prior track.
/// May request more tracks when crossing a page boundary.
fn skip(state: &mut AppState, delta: i32) -> Vec<Effect> {
    if delta < 0 {
        let progress = state.display_progress();
        if progress.as_secs() >= 3 {
            state.playback.progress = Duration::ZERO;
            state.last_sync = Instant::now();
            return vec![Effect::Seek { position_ms: 0 }];
        }
    }

    if state.playback.shuffle && delta > 0 && !state.shuffle_order.is_empty() {
        state.shuffle_cursor = (state.shuffle_cursor + 1).min(state.shuffle_order.len().saturating_sub(1));
    }

    match (state.active_context.clone(), next_track(state, delta)) {
        (Some(ctx), Some(t)) => start_track(state, ctx, t),
        (Some(ctx), None) if delta > 0 && state.tracks.has_more() && !state.tracks.loading => {
            state.pending_advance = true;
            state.tracks.loading = true;
            vec![Effect::FetchTracks { context: ctx, offset: state.tracks.items.len() as u32 }]
        }
        _ => vec![],
    }
}

/// Fired when the player finishes a track: advance per repeat mode, or stop at
/// the end of the list. Requests the next page when the loaded list is exhausted.
fn advance(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.active_context.clone() else { return vec![] };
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
    if state.tracks.has_more() && !state.tracks.loading {
        state.pending_advance = true;
        state.tracks.loading = true;
        return vec![Effect::FetchTracks { context: ctx, offset: state.tracks.items.len() as u32 }];
    }
    if state.playback.repeat == RepeatMode::Context {
        if let Some(t) = state.tracks.items.first().cloned() {
            return start_track(state, ctx, t);
        }
    }
    state.playback.is_playing = false;
    vec![]
}

fn move_selection(state: &mut AppState, delta: i32) -> Vec<Effect> {
    fn step(sel: &mut usize, len: usize, delta: i32) {
        if len == 0 {
            return;
        }
        *sel = (*sel as i32 + delta).rem_euclid(len as i32) as usize;
    }
    // Search overlay captures movement when open.
    if let Overlay::Search { results: Loadable::Loaded(res), selected, .. } = &mut state.overlay {
        step(selected, res.len(), delta);
        return vec![];
    }
    match state.focus {
        Pane::Library => match state.lib_mode {
            crate::app::state::LibraryMode::Playlists => {
                step(&mut state.playlists.selected, state.playlists.items.len(), delta)
            }
            crate::app::state::LibraryMode::Artists => {
                step(&mut state.artists.selected, state.artists.items.len(), delta)
            }
            crate::app::state::LibraryMode::Albums => {
                step(&mut state.albums.selected, state.albums.items.len(), delta)
            }
        },
        Pane::Tracks => {
            step(&mut state.tracks.selected, state.tracks.items.len(), delta);
            if state.tracks.near_end(LOAD_MARGIN) {
                return request_more_tracks(state);
            }
        }
        Pane::NowPlaying => {}
    }
    vec![]
}

fn activate(state: &mut AppState) -> Vec<Effect> {
    // Search overlay has priority when open.
    if let Overlay::Search { results: Loadable::Loaded(res), selected, .. } = &state.overlay {
        let selected = *selected;
        match res {
            crate::app::model::SearchResults::Tracks(tracks) => {
                if let Some(t) = tracks.get(selected).cloned() {
                    state.tracks.items = tracks.clone();
                    state.tracks.total = tracks.len() as u32;
                    state.tracks.selected = selected;
                    state.tracks_duration = tracks.iter().map(|t| t.duration).sum();
                    state.active_context = Some("spotui:search".into());
                    state.overlay = Overlay::None;
                    return start_track(state, "spotui:search".into(), t);
                }
            }
            crate::app::model::SearchResults::Artists(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    state.overlay = Overlay::None;
                    state.active_context = Some(uri.clone());
                    state.tracks = Default::default();
                    state.tracks.loading = true;
                    state.tracks_duration = std::time::Duration::ZERO;
                    return vec![Effect::FetchTracks { context: uri, offset: 0 }];
                }
            }
            crate::app::model::SearchResults::Albums(items) => {
                if let Some(a) = items.get(selected) {
                    let uri = a.uri.clone();
                    state.overlay = Overlay::None;
                    state.active_context = Some(uri.clone());
                    state.tracks = Default::default();
                    state.tracks.loading = true;
                    state.tracks_duration = std::time::Duration::ZERO;
                    return vec![Effect::FetchTracks { context: uri, offset: 0 }];
                }
            }
            crate::app::model::SearchResults::Playlists(items) => {
                if let Some(p) = items.get(selected) {
                    let uri = p.uri.clone();
                    state.overlay = Overlay::None;
                    state.active_context = Some(uri.clone());
                    state.tracks = Default::default();
                    state.tracks.loading = true;
                    state.tracks_duration = std::time::Duration::ZERO;
                    return vec![Effect::FetchTracks { context: uri, offset: 0 }];
                }
            }
        }
    }

    match state.focus {
        Pane::Tracks => {
            if let (Some(ctx), Some(t)) =
                (state.active_context.clone(), state.tracks.items.get(state.tracks.selected).cloned())
            {
                return start_track(state, ctx, t);
            }
        }
        Pane::Library => match state.lib_mode {
            crate::app::state::LibraryMode::Playlists => {
                if let Some(p) = state.playlists.items.get(state.playlists.selected).cloned() {
                    state.active_context = Some(p.uri.clone());
                    state.tracks = Default::default();
                    state.tracks.loading = true;
                    state.tracks_duration = std::time::Duration::ZERO;
                    return vec![Effect::FetchTracks { context: p.uri, offset: 0 }];
                }
            }
            crate::app::state::LibraryMode::Artists => {
                if let Some(a) = state.artists.items.get(state.artists.selected).cloned() {
                    state.active_context = Some(a.uri.clone());
                    state.tracks = Default::default();
                    state.tracks.loading = true;
                    state.tracks_duration = std::time::Duration::ZERO;
                    return vec![Effect::FetchTracks { context: a.uri, offset: 0 }];
                }
            }
            crate::app::state::LibraryMode::Albums => {
                if let Some(a) = state.albums.items.get(state.albums.selected).cloned() {
                    state.active_context = Some(a.uri.clone());
                    state.tracks = Default::default();
                    state.tracks.loading = true;
                    state.tracks_duration = std::time::Duration::ZERO;
                    return vec![Effect::FetchTracks { context: a.uri, offset: 0 }];
                }
            }
        },
        Pane::NowPlaying => {}
    }
    vec![]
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
    if let Overlay::Search { query, category, results, selected } = &mut state.overlay {
        f(query);
        *selected = 0;
        if query.len() >= 2 {
            *results = Loadable::Loading;
            return vec![Effect::Search { query: query.clone(), cat: *category }];
        }
        *results = Loadable::NotLoaded;
    }
    vec![]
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
            vec![Effect::SetShuffle(state.playback.shuffle)]
        }
        "repeat" => {
            state.playback.repeat = state.playback.repeat.cycle();
            vec![Effect::SetRepeat(state.playback.repeat)]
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
