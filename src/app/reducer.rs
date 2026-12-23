//! The reducer: the only place `AppState` mutates. Pure and synchronous — it
//! takes an Action, updates state, and returns Effects for the runtime to
//! perform. No awaits, no I/O, no framework types.

use std::time::{Duration, Instant};

use super::action::{Action, Edit, Effect};
use super::filter;
use super::filter::{plain, shows};
use super::lookup::{self, Added, Listed, Lookup, Request};
use super::model::{self, Connection, Loadable, RepeatMode, SearchResults, Track, Uri};
use super::ports::{LengthPage, Page};
use super::settings::{fit_width, Row, SettingsPage};
use super::state::{
    step, AppState, ArtistPage, Background, CachedTracks, Deck, LibraryMode, Overlay, Paged, Pane, Recheck, Typing,
    Update, View,
};

const LOAD_MARGIN: usize = 10;
/// Releases come 10 per call, so page in closer to the end.
const RELEASE_MARGIN: usize = 3;
/// Rest before the next page is asked for (`page_due`).
const PAGE_IDLE: Duration = Duration::from_millis(300);
/// Search pages are only 10 long, so page in a little before the end.
const SEARCH_MARGIN: usize = 3;
/// Spotify refuses a longer query.
const QUERY_MAX: usize = 250;
/// Typing pause after which the query is sent.
const SEARCH_IDLE: Duration = Duration::from_millis(300);
/// Covers kept in memory (each ~12 KB), oldest out first.
const COVER_CACHE_CAP: usize = 512;
/// Cards, nearest the cursor, whose covers an artist page loads. Under the cap,
/// or they would push each other out and load for ever.
const COVER_WANTED: usize = 500;
/// Covers an artist page fetches at a time.
const COVER_BATCH: usize = 3;
/// Rest between batches that downloaded something.
const COVER_PAUSE: Duration = Duration::from_millis(250);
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

/// How long quitting waits for a library change on its way.
const QUIT_WAIT: Duration = Duration::from_secs(5);

pub(super) fn set_error(state: &mut AppState, msg: String) {
    let msg = if msg.trim().is_empty() { "Something went wrong, and Spotify gave no details.".into() } else { msg };
    state.last_error = Some(msg);
    state.notice = None;
    state.error_at = Instant::now();
}

fn set_notice(state: &mut AppState, icon: &'static str, msg: String) {
    state.notice = Some((icon, msg));
    state.last_error = None;
    state.error_at = Instant::now();
}

pub fn reduce(state: &mut AppState, action: Action) -> Vec<Effect> {
    let mut effects = apply_action(state, action);
    // Whatever moved the cursor or changed what's shown.
    effects.extend(next_covers(state));
    once(state, effects)
}

/// A page of tracks or a cover on its way isn't asked for again, however it
/// came to be wanted: its reply serves. Applied once, to what leaves the reducer.
fn once(state: &mut AppState, mut effects: Vec<Effect>) -> Vec<Effect> {
    effects.retain(|e| match e {
        Effect::FetchTracks { context, offset } => state.fetching.insert((context.clone(), *offset)),
        Effect::FetchCover { url } => {
            !state.cover_asks.contains_key(url) && state.cover_asks.insert(url.clone(), false).is_none()
        }
        _ => true,
    });
    effects
}

fn apply_action(state: &mut AppState, action: Action) -> Vec<Effect> {
    use Action::*;
    match action {
        FocusPane(p) => {
            state.focus = p;
            vec![]
        }
        SetLibraryMode(mode) => {
            state.focus = Pane::Library;
            state.lib_mode = mode;
            // Artists and albums load the first time they're shown, and any list
            // again if that failed. One already on its way is never asked twice.
            match mode {
                LibraryMode::Playlists if state.playlists.items.is_empty() && !state.playlists.loading => {
                    state.playlists.loading = true;
                    vec![Effect::FetchPlaylists { offset: 0 }]
                }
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
            if state.focus == Pane::Library {
                state.lib_width = fit_width(i32::from(state.lib_width) + delta);
            }
            vec![]
        }
        MoveSelection(delta) => move_selection(state, delta),
        MoveAcross(delta) => {
            if state.focus != Pane::Tracks {
                return vec![];
            }
            if let View::Settings(page) = &state.view {
                return change_setting(state, Row::ALL[page.selected], delta);
            }
            let before = cursor(state);
            if let View::Artist(page) = &mut state.view {
                let n = page.choices().len();
                page.selected = step(page.selected, n, delta, page.fully_loaded());
            }
            rest_then_page(state, before)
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
        TogglePlay if state.playback.track.is_none() => vec![],
        TogglePlay if !state.playback.is_playing && state.deck == Deck::Empty => {
            let (ctx, t) = (state.playing_context.clone(), state.playback.track.clone());
            t.map(|t| start_track(state, ctx.unwrap_or_default(), t)).unwrap_or_default()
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
            let Some(length) = state.playback.track.as_ref().map(|t| t.duration) else { return vec![] };
            if state.deck == Deck::Empty {
                return vec![];
            }
            // We own playback state (no poll to correct it), so update locally.
            let to = Duration::from_secs(state.display_progress().as_secs().saturating_add_signed(secs)).min(length);
            state.playback.progress = to;
            state.last_sync = Instant::now();
            vec![Effect::Seek { position_ms: to.as_millis() as u32 }]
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
        SearchInput(c) => match &state.overlay {
            Overlay::Search { query, .. } if query.chars().count() >= QUERY_MAX => {
                fail(state, &format!("A search can be {QUERY_MAX} characters at most."))
            }
            _ => search_edit(state, |q| q.push(c)),
        },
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
            if let Overlay::Search { results: Loadable::Failed, .. } = &state.overlay {
                state.last_error = None;
            }
            state.overlay = Overlay::None;
            state.confirm = None;
            vec![]
        }

        OpenCommand => {
            state.overlay = Overlay::Command { input: String::new() };
            state.typing = Typing::default();
            state.confirm = None;
            vec![]
        }
        KeyAfter(waited) => {
            state.typing.key(waited);
            vec![]
        }
        ToggleKeys => {
            state.keys_open = !state.keys_open;
            vec![]
        }
        CommandInput(c) => {
            if let Overlay::Command { input } = &mut state.overlay {
                input.push(c);
                state.confirm = None;
            }
            vec![]
        }
        CommandBackspace => {
            if let Overlay::Command { input } = &mut state.overlay {
                input.pop();
                state.confirm = None;
            }
            vec![]
        }
        SubmitCommand => submit_command(state),

        LoadedPlaylists(p) => {
            state.playlists.absorb(p);
            vec![]
        }
        Rechecked(p) => rechecked(state, p),
        RecheckedList(uri, now) => rechecked_list(state, uri, now),
        UpdatedTracks(uri, p) => updated_page(state, uri, p),
        LoadedPlaylistLengths { uri, offset, page } => playlist_length_page(state, uri, offset, page),
        LoadedArtists(p) => {
            state.artists.absorb(p);
            // Rows show what's already on disk from earlier visits: no HTTP.
            let uris: Vec<Uri> = state
                .artists
                .items
                .iter()
                .map(|a| a.uri.clone())
                .filter(|u| state.release_totals.get(u).is_none())
                .collect();
            if uris.is_empty() {
                vec![]
            } else {
                vec![Effect::PeekReleases { uris }]
            }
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
            // Asked for before an edit moved where it starts.
            if state.albums.outdated.take_if(|at| *at == p.offset).is_some() {
                return vec![Effect::FetchAlbums { offset: state.albums.next_offset() }];
            }
            state.albums.absorb(p);
            vec![]
        }
        LoadedTracks(ctx, p) => {
            state.fetching.remove(&(ctx.clone(), p.offset));
            // An album picked to play (Ctrl+Enter on an artist page) plays once its
            // first page is in; the same page also fills the list if it's on screen.
            let picked = state
                .pending_album
                .take_if(|(uri, _)| p.offset == 0 && *uri == ctx)
                .map(|(_, back)| (Paged { items: p.items.clone(), total: p.total, ..Default::default() }, back));
            let mut fx = tracks_loaded(state, ctx.clone(), p);
            if let Some((list, back)) = picked {
                fx.extend(play_album(state, ctx, list, back));
            }
            fx
        }
        LoadedCover(url, None) => {
            batch_reply(state, &url, true);
            state.cover_asks.insert(url, true);
            vec![]
        }
        LoadedCover(url, Some(cover)) => {
            batch_reply(state, &url, !cover.from_disk);
            state.cover_asks.remove(&url);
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
        LoadedReleases(uri, group, releases) => {
            let first = releases.offset == 0;
            if let Some(page) = artist_page_mut(state, &uri) {
                page.add_releases(group, releases);
                // The library row's release count comes free with the page.
                if group.is_none() {
                    let total = page.releases.total;
                    state.release_totals.put(&uri, total);
                }
            }
            clamp_artist_cursor(state);
            // A filter that waited for this page reads its group now, if it must.
            if first && group.is_none() && matches!(&state.view, View::Artist(p) if p.uri == uri && !p.shown_read()) {
                return load_releases(state);
            }
            vec![]
        }
        GoToPlaying => go_to_playing(state),
        Back if matches!(state.view, View::Settings(_)) => close_settings(state),
        Back => match state.back.pop() {
            Some(uri) if !uri.starts_with("spotify:artist:") => back_to_list(state, uri),
            Some(uri) => {
                let left = state.active_context.clone();
                let fx = open_artist(state, uri, true);
                // On the card just left, which after `g` isn't the last one opened.
                if let (View::Artist(page), Some(left)) = (&mut state.view, left) {
                    page.select(&left);
                }
                fx
            }
            None => vec![],
        },
        // `n` came first: another song is starting already.
        TrackEnded(uri) if state.playback.track.as_ref().is_none_or(|t| t.uri != uri) => vec![],
        TrackEnded(_) => {
            state.failed_in_row = 0;
            // The bar stays full while the next page is read.
            state.playback.progress = state.display_progress();
            state.deck = Deck::Empty;
            advance(state)
        }
        PlayerAt(uri, position) => {
            let current = state.playback.track.as_ref().is_some_and(|t| t.uri == uri);
            if current && state.deck != Deck::Empty {
                state.deck = Deck::Loaded;
                state.stream_failing = false;
                state.failed_in_row = 0;
                state.playback.progress = position;
                state.last_sync = Instant::now();
            }
            vec![]
        }
        PreloadNext => preload_next(state),
        // Only a restart helps then, whatever a reconnect on its way comes to.
        Connection(_) if state.connection == model::Connection::NoSound => vec![],
        Connection(c) => connection_changed(state, c),
        Reconnect if !state.needs_reconnect() => vec![],
        Reconnect => {
            if let Some(left) = state.reconnect_wait() {
                return fail(state, &format!("You can reconnect again in {}s.", left.as_secs() + 1));
            }
            state.reconnected_at = Some(Instant::now());
            // At once, so pressing it again can't start another.
            connection_changed(state, model::Connection::Reconnecting);
            vec![Effect::Reconnect]
        }
        // The stream is down: failures are expected, and nothing should skip.
        PlaybackFailed(..) if state.connection != model::Connection::Online => vec![],
        // The next song couldn't be made ready, or one skipped since: this one plays on.
        PlaybackFailed(uri, _) if state.playback.track.as_ref().is_some_and(|t| t.uri != uri) => vec![],
        // A stream error often passes: once more, where it was, before anything is said.
        PlaybackFailed(uri, _) if !state.retried && state.playback.track.is_some() => {
            state.retried = true;
            state.playback.progress = state.display_progress();
            reload(state, uri)
        }
        PlaybackFailed(_, msg) => {
            state.playback.progress = state.display_progress();
            state.deck = Deck::Empty;
            set_error(state, format!("playback failed: {msg}"));
            // On to the next track instead of stalling, but not through the
            // whole list when nothing can play.
            state.failed_in_row += 1;
            if state.failed_in_row < MAX_FAILED_IN_ROW {
                return advance(state);
            }
            state.failed_in_row = 0;
            state.stream_failing = true;
            set_error(
                state,
                "Several tracks in a row couldn't play. Check your connection, press R for a fresh connection to Spotify, then play a track again.".into(),
            );
            state.playback.is_playing = false;
            vec![]
        }
        Unavailable(uri) => song_unavailable(state, uri),
        Tick => {
            if state.error_at.elapsed() >= ERROR_TTL {
                state.last_error = None;
                state.notice = None;
            }
            if state.quitting.is_some_and(|since| !state.changing || since.elapsed() >= QUIT_WAIT) {
                state.should_quit = true;
            }
            let mut fx = due_search(state);
            if let Some((_, list)) = state.page_due.take_if(|(due, _)| Instant::now() >= *due) {
                // Not for another list the keys have moved to since.
                if list == cursor(state).0 {
                    fx.extend(page_in(state));
                }
            }
            fx.extend(next_update(state));
            fx.extend(next_background(state));
            fx
        }
        Edited(edit) => edited(state, edit),
        AlreadyAdded(edit) => {
            state.changing = false;
            if let Edit::Add { playlist, track } = &edit {
                set_notice(state, edit_icon(&edit), already_in(track, playlist));
            }
            vec![]
        }
        ReadAdded(lookup, all) => {
            state.changing = false;
            let found = lookup.found_in(&all);
            let mut fx = keep_list(state, &lookup, all);
            fx.extend(remove_found(state, &lookup, found));
            fx
        }
        CheckedSaved(uri, saved) => {
            state.checking.remove(&uri);
            // An edit since then knows better.
            if let Some(saved) = saved {
                state.saved.entry(uri.clone()).or_insert(saved);
            }
            change_checked(state, &uri)
        }
        CreatedPlaylist(p) => {
            state.changing = false;
            edited_during_recheck(state);
            // It has no songs yet, so its length needs no call.
            state.playlist_lengths.put(&p.uri, Some(Duration::ZERO));
            set_notice(state, "+", format!("Created “{}”", p.name));
            add_playlist(state, p);
            vec![]
        }
        // The background lane's failures are never shown.
        PortFailed(Effect::FetchPlaylistLengths { uri, offset }, _) => playlist_length_page(state, uri, offset, None),
        Retrying(id, said) => {
            state.retrying.retain(|(call, _)| *call != id);
            if let Some(said) = said {
                // Newer than whatever is up.
                state.last_error = None;
                state.notice = None;
                state.retrying.push((id, said));
            }
            vec![]
        }
        PortFailed(effect, msg) => {
            request_failed(state, &effect);
            set_error(state, msg);
            vec![]
        }
        // Unlike a second Ctrl+C, another one from the system doesn't cut the wait short.
        Terminate if state.quitting.is_some() => vec![],
        Quit | Terminate => quit(state),
    }
}

/// A page of `ctx`'s tracks: it joins the list on screen and/or the play
/// queue when it continues them.
fn tracks_loaded(state: &mut AppState, ctx: Uri, p: Page<Track>) -> Vec<Effect> {
    let again = read_again(state, &ctx, p.offset);
    if !again.is_empty() {
        return again;
    }
    // A page joins a list only if it continues it, so a stale page
    // (the user switched lists meanwhile) or a repeated one is dropped.
    let continues = |list: &Paged<Track>| p.offset == list.next_offset();
    let for_view = state.active_context.as_deref() == Some(ctx.as_str()) && continues(&state.tracks);
    let for_queue = state.playing_context.as_deref() == Some(ctx.as_str()) && continues(&state.play_queue);
    if !for_view && !for_queue {
        return vec![];
    }
    let first_page = p.offset == 0;
    if for_queue {
        let before = state.play_queue.items.len();
        state.play_queue.absorb(p.clone());
        if state.playback.shuffle {
            extend_shuffle_order(state, before);
        }
        state.queue = upcoming(state, 10);
        // `g` goes back to the copy in memory, so it reads on too.
        if let Some(kept) = state.track_cache.peek(&ctx).filter(|_| !for_view).cloned() {
            let mut kept = Paged::from(kept);
            if continues(&kept) {
                kept.absorb(p.clone());
                let duration = kept.items.iter().map(|t| t.duration).sum();
                state.track_cache.put(&ctx, &kept, duration, false);
            }
        }
    }
    if for_view {
        state.tracks.absorb(p);
        tracks_changed(state, &ctx, first_page);
        state.last_error = None;
    }
    let mut fx = if for_view { find_song(state) } else { vec![] };
    if for_queue && state.pending_advance {
        state.pending_advance = false;
        fx.extend(next_in_queue(state));
    }
    fx
}

/// The songs on screen grew or were replaced: what's derived from them follows.
fn tracks_changed(state: &mut AppState, ctx: &Uri, first_page: bool) {
    state.tracks_duration = state.tracks.items.iter().map(|t| t.duration).sum();
    remember(state, first_page);
    // An emptied list isn't remembered, so its old copy has to go.
    if state.tracks.items.is_empty() {
        state.track_cache.remove(ctx);
    }
    clamp_artist_cursor(state);
    if !state.tracks.has_more() {
        read_whole(state, ctx, state.tracks.items.len(), state.tracks_duration);
    }
}

/// A fully loaded playlist gives its exact stats for free.
fn read_whole(state: &mut AppState, uri: &Uri, songs: usize, length: Duration) {
    if let Some(row) = state.playlists.items.iter_mut().find(|p| p.uri == *uri) {
        row.track_count = songs as u32;
        state.playlist_lengths.put(uri, Some(length));
    }
}

/// Read a changed list again in the background, after any that wait already.
/// The songs here stay up until it's in.
fn start_update(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    match state.updates.iter_mut().find(|u| u.uri == uri) {
        Some(update) => update.restart(),
        None => state.updates.push_back(Update { uri, new: Paged::default() }),
    }
    set_notice(state, "↻", "There are new changes. Updating in the background.".into());
    next_update(state)
}

fn updating(state: &AppState, uri: &str) -> bool {
    state.updates.iter().any(|u| u.uri == uri)
}

/// The next page of the first list being updated: one call at a time, none
/// while a library change is on its way.
fn next_update(state: &mut AppState) -> Vec<Effect> {
    let Some(Update { uri, new }) = state.updates.front_mut().filter(|u| !u.new.loading && !state.changing) else {
        return vec![];
    };
    new.loading = true;
    vec![Effect::UpdateTracks { context: uri.clone(), offset: new.next_offset() }]
}

/// A page read again. The new list takes over once it holds as many songs as
/// were loaded, the one under the cursor included.
fn updated_page(state: &mut AppState, uri: Uri, p: Page<Track>) -> Vec<Effect> {
    let on_screen = state.active_context.as_ref() == Some(&uri);
    let old = if on_screen {
        Some(state.tracks.songs_at(state.tracks.selected))
    } else {
        state.track_cache.peek(&uri).cloned().map(Paged::from)
    };
    let Some(Update { new, .. }) = state.updates.front_mut().filter(|u| u.uri == uri && u.new.loading) else {
        return vec![];
    };
    new.loading = false;
    // The list was edited here meanwhile: this page may be from before or after.
    if new.outdated.take().is_some() || state.changing {
        return next_update(state);
    }
    let Some(old) = old else {
        state.updates.pop_front(); // it left the cache, so opening it reads it anyway
        return next_update(state);
    };
    let from = new.next_offset();
    new.absorb(p);
    let known = if uri == model::LIKED_URI { known_rest(&old, new) } else { None };
    if let Some(at) = known {
        new.items.extend_from_slice(&old.items[at..]);
    }
    let row = old.selected;
    let on = old.items.get(row).map(|t| &t.uri);
    // A list can hold a song twice: stay on the same copy.
    let copy = old.items.iter().take(row).filter(|t| Some(&t.uri) == on).count();
    let copies: Vec<usize> = (0..new.items.len()).filter(|&i| Some(&new.items[i].uri) == on).collect();
    // Songs added above it moved it down by as many.
    let reach = row + new.total.saturating_sub(old.total) as usize;
    let whole = !old.has_more() && !old.items.is_empty();
    let short = whole || new.items.len() < old.items.len() || copies.len() <= copy && new.items.len() <= reach;
    if known.is_none() && short && new.has_more() && new.next_offset() > from {
        return next_update(state);
    }
    let same = new.items.iter().map(|t| &t.uri).eq(old.items.iter().map(|t| &t.uri));
    let same = same && (known.is_some() || !new.has_more());
    let selected = copies.get(copy).or(copies.last()).copied().unwrap_or(row);
    let mut list = Paged { selected, ..std::mem::take(new) };
    state.updates.pop_front();
    if on_screen {
        // A page the cursor asked for may be on its way: it counts if it still fits.
        if state.tracks.loading && state.tracks.next_offset() == list.next_offset() {
            list.loading = true;
            list.outdated = state.tracks.outdated;
        }
        onto_shown(&mut list, &state.tracks_filter);
        state.tracks = list;
        tracks_changed(state, &uri, true);
    } else if list.items.is_empty() {
        state.track_cache.remove(&uri);
    } else {
        onto_shown(&mut list, "");
        let length = list.items.iter().map(|t| t.duration).sum();
        state.track_cache.put(&uri, &list, length, true);
        if !list.has_more() {
            read_whole(state, &uri, list.items.len(), length);
        }
    }
    if same {
        recheck_done(state, false);
    }
    next_update(state)
}

/// Where the rest of Liked Songs starts in the `old` list, once that's known to
/// be right. New songs only go on top, so with as many left after the last one
/// read as there were, they're the same ones: no need to read them.
fn known_rest(old: &Paged<Track>, new: &Paged<Track>) -> Option<usize> {
    if old.skipped != 0 || new.skipped != 0 {
        return None; // where the songs left out were isn't known
    }
    let last = new.items.last()?;
    let at = old.items.iter().position(|t| t.uri == last.uri)? + 1;
    (old.total.checked_sub(at as u32) == new.total.checked_sub(new.items.len() as u32)).then_some(at)
}

/// The page at `offset` was on its way when its list was edited: ask for it
/// where it starts now. One call when both lists wait for the same page.
fn read_again(state: &mut AppState, ctx: &Uri, offset: u32) -> Vec<Effect> {
    let mut starts = Vec::new();
    for (list, of) in [(&mut state.tracks, &state.active_context), (&mut state.play_queue, &state.playing_context)] {
        if of.as_ref() == Some(ctx) && list.outdated.take_if(|at| *at == offset).is_some() {
            starts.push(list.next_offset());
        }
    }
    starts.dedup();
    starts.into_iter().map(|offset| Effect::FetchTracks { context: ctx.clone(), offset }).collect()
}

/// Start the next background job unless one is running: the row nearest the
/// cursor, in the library list on screen, whose extra info isn't cached or
/// has gone stale.
fn next_background(state: &mut AppState) -> Vec<Effect> {
    if state.background.is_some() || !state.updates.is_empty() {
        return vec![];
    }
    let (job, effect) = match state.lib_mode {
        LibraryMode::Playlists => {
            let f = state.lib_filter();
            let Some(p) =
                near_cursor(&state.playlists).find(|p| shows(*p, f) && !state.playlist_lengths.is_fresh(&p.uri))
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
    state.retried = false;
    state.cover_asks.retain(|_, failed| !*failed);
    state.deck = Deck::Loading;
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
    state.stream_failing = false;
    state.connection = c;
    if !back_online {
        return vec![];
    }
    state.failed_in_row = 0;
    let play = std::mem::take(&mut state.resume_on_reconnect);
    let Some(t) = state.playback.track.clone() else { return vec![] };
    state.playback.is_playing = play;
    reload(state, t.uri)
}

/// Load the current song again where it was, playing or paused.
fn reload(state: &mut AppState, track: Uri) -> Vec<Effect> {
    state.deck = Deck::Loading;
    state.last_sync = Instant::now();
    vec![Effect::Play {
        context: state.playing_context.clone().unwrap_or_default(),
        track,
        position_ms: state.playback.progress.as_millis() as u32,
        paused: !state.playback.is_playing,
    }]
}

/// Show the list that's playing with the cursor on the current song: the copy
/// in memory, or rebuilt from the play queue (search results aren't cached).
/// No calls either way.
fn go_to_playing(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.playing_context.clone() else { return vec![] };
    state.focus = Pane::Tracks;
    if matches!(state.view, View::Settings(_)) {
        state.view = View::Tracks; // the list behind it may be the one playing
    }
    let playing = state.playback.track.as_ref().map(|t| t.uri.clone());
    let is_playing = |t: &Track| Some(&t.uri) == playing.as_ref();
    let on_screen = matches!(state.view, View::Tracks) && state.active_context.as_deref() == Some(ctx.as_str());
    if !on_screen {
        park_view(state);
        remember(state, false);
        // The copy in memory follows edits, the queue doesn't. Read as far as the
        // queue, it's right even without the playing song: that one was removed.
        // A search kept there may be another one.
        let read = state.play_queue.next_offset();
        let right = |c: &CachedTracks| c.next_offset() >= read || c.items.iter().any(is_playing);
        let kept = state.track_cache.peek(&ctx).filter(|c| ctx != "spotui:search" && right(c));
        if let Some(kept) = kept.cloned() {
            show_cached(state, kept);
        } else {
            state.tracks = state.play_queue.songs();
            state.tracks_duration = state.tracks.items.iter().map(|t| t.duration).sum();
        }
        state.active_context = Some(ctx);
    }
    // Also when on screen: it may have been opened another way since.
    state.back = state.playing_back.clone();
    // The playing song must show, if it's still in the list.
    state.tracks_filter.clear();
    state.go_to_song = None;
    // The list on screen may have changed since: then the first copy will do.
    let at = state.play_queue.selected;
    let found = if state.tracks.items.get(at).is_some_and(is_playing) {
        Some(at)
    } else {
        state.tracks.items.iter().position(is_playing)
    };
    if let Some(i) = found {
        state.tracks.selected = i;
    }
    let ctx = state.active_context.clone().unwrap_or_default();
    check_saved(state, &ctx).into_iter().collect()
}

/// Marked in the queue, so it's passed over from now on. Not a failed
/// connection, so it doesn't count towards stopping.
fn song_unavailable(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    let playing = state.playback.track.iter_mut();
    playing.chain(&mut state.play_queue.items).filter(|t| t.uri == uri).for_each(|t| t.playable = false);
    state.queue = upcoming(state, 10);
    let Some(t) = state.playback.track.clone().filter(|t| t.uri == uri) else { return vec![] };
    if state.connection != Connection::Online {
        return vec![];
    }
    set_error(state, unavailable(&t));
    state.deck = Deck::Empty;
    advance(state)
}

fn unavailable(t: &Track) -> String {
    format!("“{}” isn't available on Spotify, so it can't play.", t.title)
}

/// Play the list on screen from its cursor: it becomes the play queue.
fn play_from_view(state: &mut AppState, context: Uri) -> Vec<Effect> {
    let list = Paged { selected: state.tracks.selected, ..state.tracks.songs() };
    let back = state.back.clone();
    play_list(state, context, list, back)
}

/// An album from an artist page, from track 1, with it as the queue. Kept in
/// the track cache, so playing it again costs nothing.
fn play_album(state: &mut AppState, album: Uri, list: Paged<Track>, back: Vec<Uri>) -> Vec<Effect> {
    let list = Paged { selected: 0, ..list };
    let duration = list.items.iter().map(|t| t.duration).sum();
    state.track_cache.put(&album, &list, duration, true);
    play_list(state, album, list, back)
}

/// Play `list` (from `context`) from its cursor, as the play queue; `back` is
/// the Esc trail `g` returns with.
fn play_list(state: &mut AppState, context: Uri, list: Paged<Track>, back: Vec<Uri>) -> Vec<Effect> {
    let at = list.selected;
    if at >= list.items.len() {
        return vec![];
    }
    state.failed_in_row = 0;
    state.pending_album = None;
    state.playing_back = back;
    state.playing_name = state.context_name(&context);
    state.playing_context = Some(context.clone());
    state.play_queue = list;
    if state.playback.shuffle {
        rebuild_shuffle_order(state);
    }
    play_at(state, context, at)
}

/// Play the queue's song at `at`.
fn play_at(state: &mut AppState, context: Uri, at: usize) -> Vec<Effect> {
    let Some(t) = state.play_queue.items.get(at).cloned() else { return vec![] };
    state.play_queue.selected = at;
    // A page still on its way for `n` mustn't move on from here.
    state.pending_advance = false;
    start_track(state, context, t)
}

/// The songs coming up, in the order they'll play: shuffle order when
/// shuffling, and the start of the list again on repeat-all once the whole
/// list has played. Repeat-one isn't spelled out here (↻¹ shows it), so
/// "Next:" names the song `n` moves to.
fn upcoming(state: &AppState, n: usize) -> Vec<Track> {
    let len = state.play_queue.items.len();
    let songs = |turns: std::ops::Range<usize>, n| -> Vec<Track> {
        turns.filter_map(|turn| song_at(state, turn)).filter(|t| t.playable).take(n).cloned().collect()
    };
    let next = songs(turn_now(state) + 1..len, n);
    if next.is_empty() && goes_round(state) {
        return songs(0..len, 1);
    }
    next
}

/// A random number in `0..n` (SplitMix64).
fn random_below(state: &mut AppState, n: usize) -> usize {
    state.rng = state.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = state.rng;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) % n as u64) as usize
}

/// Shuffle the play queue (Fisher–Yates), the current track first.
fn rebuild_shuffle_order(state: &mut AppState) {
    let len = state.play_queue.items.len();
    let mut order: Vec<usize> = (0..len).collect();
    for i in (1..len).rev() {
        let j = random_below(state, i + 1);
        order.swap(i, j);
    }
    if let Some(idx) = order.iter().position(|&i| i == state.play_queue.selected) {
        order.swap(0, idx);
    }
    state.shuffle_order = order;
    state.shuffle_cursor = 0;
}

/// Tracks from `from` on joined the queue: each goes to a random place among
/// the songs still to come, so what played (Previous) stays as it was.
fn extend_shuffle_order(state: &mut AppState, from: usize) {
    if state.shuffle_order.is_empty() {
        return rebuild_shuffle_order(state);
    }
    for i in from..state.play_queue.items.len() {
        let ahead = state.shuffle_order.len() - state.shuffle_cursor;
        let at = state.shuffle_cursor + 1 + random_below(state, ahead);
        state.shuffle_order.insert(at, i);
    }
}

/// Repeat-all starts the list over after its last song, once all of it is here.
fn goes_round(state: &AppState) -> bool {
    state.playback.repeat == RepeatMode::Context && !state.play_queue.has_more()
}

/// The queue index of the `turn`th song to play: shuffle has its own order.
fn queue_index(state: &AppState, turn: usize) -> Option<usize> {
    if state.playback.shuffle {
        return state.shuffle_order.get(turn).copied();
    }
    (turn < state.play_queue.items.len()).then_some(turn)
}

fn song_at(state: &AppState, turn: usize) -> Option<&Track> {
    state.play_queue.items.get(queue_index(state, turn)?)
}

/// The current song's turn. By place, not by song: a list can hold the same
/// one twice.
fn turn_now(state: &AppState) -> usize {
    if state.playback.shuffle {
        state.shuffle_cursor
    } else {
        state.play_queue.selected
    }
}

/// The turn of the nearest song that can play, going `step` (1 or -1) at a
/// time. None at either end, or if more has to be read.
fn turn_at(state: &AppState, step: i32) -> Option<usize> {
    let mut turn = turn_now(state);
    // Once round at most, back to the current one.
    for _ in 0..state.play_queue.items.len() {
        turn = turn.checked_add_signed(step as isize)?;
        if song_at(state, turn).is_none() {
            if step < 0 || !goes_round(state) {
                return None;
            }
            turn = 0;
        }
        if song_at(state, turn).is_some_and(|t| t.playable) {
            return Some(turn);
        }
    }
    None
}

/// What plays next, made ready. Never a page of the list: that waits until
/// it's needed.
fn preload_next(state: &AppState) -> Vec<Effect> {
    // Repeat-one needs nothing: the player still holds the song.
    if state.playback.repeat == RepeatMode::Track {
        return vec![];
    }
    let track = turn_at(state, 1).and_then(|turn| song_at(state, turn));
    track.map(|t| Effect::Preload { track: t.uri.clone() }).into_iter().collect()
}

fn play_turn(state: &mut AppState, context: Uri, turn: usize) -> Vec<Effect> {
    let Some(at) = queue_index(state, turn) else { return vec![] };
    if state.playback.shuffle {
        state.shuffle_cursor = turn;
    }
    play_at(state, context, at)
}

/// Manual skip (n / p keys). Previous always goes to the prior track (in shuffle
/// order while shuffling), and does nothing on the first one. May request more
/// tracks when crossing a page boundary.
fn skip(state: &mut AppState, delta: i32) -> Vec<Effect> {
    match (state.playing_context.clone(), turn_at(state, delta)) {
        (Some(ctx), Some(turn)) => play_turn(state, ctx, turn),
        (Some(ctx), None) if delta > 0 && state.play_queue.has_more() && !state.play_queue.loading => {
            state.pending_advance = true;
            state.play_queue.loading = true;
            vec![Effect::FetchTracks { context: ctx, offset: state.play_queue.next_offset() }]
        }
        _ => vec![],
    }
}

/// Fired when the player finishes a track: advance per repeat mode, or stop at
/// the end of the list. Requests the next page when the loaded list is exhausted.
fn advance(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.playing_context.clone() else { return vec![] };
    if state.playback.repeat == RepeatMode::Track {
        if let Some(t) = state.playback.track.clone().filter(|t| t.playable) {
            return start_track(state, ctx, t);
        }
    }
    next_in_queue(state)
}

/// The song after this one, whatever the repeat mode says about this one: the
/// next page first if it isn't here yet.
fn next_in_queue(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.playing_context.clone() else { return vec![] };
    if let Some(turn) = turn_at(state, 1) {
        return play_turn(state, ctx, turn);
    }
    if state.play_queue.has_more() && !state.play_queue.loading {
        state.pending_advance = true;
        state.play_queue.loading = true;
        return vec![Effect::FetchTracks { context: ctx, offset: state.play_queue.next_offset() }];
    }
    state.playback.is_playing = false;
    state.playback.progress = Duration::ZERO;
    vec![]
}

fn move_selection(state: &mut AppState, delta: i32) -> Vec<Effect> {
    let before = cursor(state);
    if let Overlay::Search { results: Loadable::Loaded(res), selected, total, fetched, .. } = &mut state.overlay {
        *selected = step(*selected, res.len(), delta, fetched >= total);
    } else if searching(state) {
        return vec![];
    } else {
        match state.focus {
            Pane::Library => {
                let f = &state.lib_filters[state.lib_mode.index()];
                match state.lib_mode {
                    LibraryMode::Playlists => state.playlists.move_matching(f, delta),
                    LibraryMode::Artists => state.artists.move_matching(f, delta),
                    LibraryMode::Albums => state.albums.move_matching(f, delta),
                }
            }
            Pane::Tracks => match &mut state.view {
                View::Artist(page) => page.move_rows(delta, state.artist_cols as usize, page.fully_loaded()),
                View::Tracks => {
                    if !state.tracks.items.is_empty() {
                        state.go_to_song = None; // the user is choosing now
                    }
                    state.tracks.move_matching(&state.tracks_filter, delta);
                }
                View::Settings(page) => page.selected = step(page.selected, Row::ALL.len(), delta, true),
            },
        }
    }
    rest_then_page(state, before)
}

/// The search is open: its keys never reach the list hidden behind it.
fn searching(state: &AppState) -> bool {
    matches!(state.overlay, Overlay::Search { .. })
}

/// Which list the keys move, and where it is.
fn cursor(state: &AppState) -> (u8, usize) {
    if let Overlay::Search { results: Loadable::Loaded(_), selected, .. } = &state.overlay {
        return (0, *selected);
    }
    match state.focus {
        Pane::Library => match state.lib_mode {
            LibraryMode::Playlists => (1, state.playlists.selected),
            LibraryMode::Artists => (2, state.artists.selected),
            LibraryMode::Albums => (3, state.albums.selected),
        },
        Pane::Tracks => match &state.view {
            View::Artist(page) => (4, page.selected),
            View::Tracks => (5, state.tracks.selected),
            View::Settings(page) => (6, page.selected),
        },
    }
}

/// Each move pushes `page_due` out; `Tick` asks for the page once it passes,
/// so fast scrolling costs nothing until it slows.
fn rest_then_page(state: &mut AppState, before: (u8, usize)) -> Vec<Effect> {
    let now = cursor(state);
    // A key at the end asks for more too. Pages never load on their own.
    if now != before || state.page_due.is_none_or(|(_, list)| list != now.0) {
        state.page_due = Some((Instant::now() + PAGE_IDLE, now.0));
    }
    vec![]
}

/// The next page of the list the keys move, when near its loaded end.
fn page_in(state: &mut AppState) -> Vec<Effect> {
    if let Overlay::Search { results: Loadable::Loaded(res), selected, total, fetched, loading_more, query, category } =
        &mut state.overlay
    {
        if *fetched < *total && !*loading_more && *selected + SEARCH_MARGIN >= res.len() {
            *loading_more = true;
            return vec![Effect::Search { query: search_terms(query), cat: *category, offset: *fetched }];
        }
        return vec![];
    }
    if searching(state) {
        return vec![];
    }
    let f = &state.lib_filters[state.lib_mode.index()];
    match state.focus {
        Pane::Library => match state.lib_mode {
            LibraryMode::Playlists => {
                let list = &mut state.playlists;
                if list.wants_more_matching(f, LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchPlaylists { offset: list.items.len() as u32 }];
                }
            }
            LibraryMode::Artists => {
                let list = &mut state.artists;
                if list.wants_more_matching(f, LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchArtists { after: list.items.last().map(|a| a.uri.clone()) }];
                }
            }
            LibraryMode::Albums => {
                let list = &mut state.albums;
                if list.wants_more_matching(f, LOAD_MARGIN) {
                    list.loading = true;
                    return vec![Effect::FetchAlbums { offset: list.items.len() as u32 }];
                }
            }
        },
        Pane::Tracks => match state.view {
            View::Artist(_) => return more_releases(state),
            View::Tracks if state.tracks.wants_more_matching(&state.tracks_filter, LOAD_MARGIN) => {
                return request_more_tracks(state);
            }
            View::Tracks | View::Settings(_) => {}
        },
    }
    vec![]
}

fn activate(state: &mut AppState) -> Vec<Effect> {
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
fn open_root(state: &mut AppState, uri: Uri) -> Vec<Effect> {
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
fn open_list(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    park_view(state);
    open_context(state, uri)
}

/// Esc to a list `:go` left: as it was, however long ago, so the cursor is on
/// the same song at no cost.
fn back_to_list(state: &mut AppState, uri: Uri) -> Vec<Effect> {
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
fn go_command(state: &mut AppState, line: &str) -> Vec<Effect> {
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
fn find_song(state: &mut AppState) -> Vec<Effect> {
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
fn open_artist(state: &mut AppState, uri: Uri, keep_filter: bool) -> Vec<Effect> {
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
fn wants_more_releases(state: &AppState) -> bool {
    let margin = RELEASE_MARGIN.max(state.artist_cols as usize);
    let View::Artist(page) = &state.view else { return false };
    // Name-filtered, more is read only from the last match.
    let margin = if page.name_filter.is_empty() { margin } else { 1 };
    page.shown().is_some_and(|list| !list.loading)
        && !page.fully_loaded()
        && page.selected + margin >= page.choices().len()
}

fn more_releases(state: &mut AppState) -> Vec<Effect> {
    if !wants_more_releases(state) {
        return vec![];
    }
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

fn batch_reply(state: &mut AppState, url: &str, downloaded: bool) {
    if state.cover_batch.remove(url) && downloaded {
        state.cover_due = Some(Instant::now() + COVER_PAUSE);
    }
}

/// The next few missing covers of the artist page on screen, nearest the cursor
/// first (image CDN, not the Web API). One batch at a time.
fn next_covers(state: &mut AppState) -> Vec<Effect> {
    if !state.cover_batch.is_empty() || state.cover_due.is_some_and(|due| Instant::now() < due) {
        return vec![];
    }
    let View::Artist(page) = &state.view else { return vec![] };
    let Some(list) = page.shown() else { return vec![] };
    let cards = page.choices();
    let mut near: Vec<usize> = (0..cards.len()).collect();
    near.sort_by_key(|&i| i.abs_diff(page.selected));
    let mut batch = Vec::new();
    for i in near.into_iter().take(COVER_WANTED) {
        let Some(url) = list.items[cards[i]].cover_url.as_deref() else { continue };
        if state.cover_asks.contains_key(url) || batch.iter().any(|b| b == url) {
            continue;
        }
        if want_cover(state, Some(url)).is_some() {
            batch.push(url.to_string());
            if batch.len() == COVER_BATCH {
                break;
            }
        }
    }
    state.cover_batch = batch.iter().cloned().collect();
    batch.into_iter().map(|url| Effect::FetchCover { url }).collect()
}

/// The name on the row the artist was opened from: the library list, a search
/// result (the overlay is still open while the page opens), or a song.
fn artist_name(state: &AppState, uri: &str) -> String {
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
pub(super) fn load_releases(state: &mut AppState) -> Vec<Effect> {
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
fn open_settings(state: &mut AppState) -> Vec<Effect> {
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

fn close_settings(state: &mut AppState) -> Vec<Effect> {
    match std::mem::take(&mut state.view) {
        View::Settings(SettingsPage { artist: Some(uri), .. }) => open_artist(state, uri, true),
        _ => vec![],
    }
}

/// ←/→ on a settings row. Shuffle and repeat go the same way as their keys.
fn change_setting(state: &mut AppState, row: Row, delta: i32) -> Vec<Effect> {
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
    }
    vec![]
}

/// Leave the current screen. An artist page goes back into the cache.
fn park_view(state: &mut AppState) {
    let View::Artist(page) = std::mem::take(&mut state.view) else { return };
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

fn selected_release(state: &AppState) -> Option<(Uri, Uri, u32)> {
    let View::Artist(page) = &state.view else { return None };
    let r = page.shown()?.items.get(*page.choices().get(page.selected)?)?;
    Some((page.uri.clone(), r.uri.clone(), r.track_count))
}

/// Enter: open the release (Esc comes back).
fn activate_artist_row(state: &mut AppState) -> Vec<Effect> {
    let Some((artist, uri, _)) = selected_release(state) else { return vec![] };
    state.back.push(artist);
    open_list(state, uri)
}

/// Ctrl+Enter: play the release in place, from the track cache or one call.
/// A newer pick replaces one still loading.
fn play_artist_release(state: &mut AppState) -> Vec<Effect> {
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
fn open_context(state: &mut AppState, uri: Uri) -> Vec<Effect> {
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

fn edited_during_recheck(state: &mut AppState) {
    if let Some(asked) = &mut state.recheck {
        asked.edited = true;
    }
}

/// False when an edit made here crossed the answer to `:refresh`: it may be from
/// before that, and would undo it here.
fn recheck_holds(state: &mut AppState) -> bool {
    let holds = state.recheck.take().is_some_and(|asked| !asked.edited) && !state.changing;
    if !holds {
        state.refreshed_at = None;
        set_error(state, "Your library changed meanwhile. Type :refresh again.".into());
    }
    holds
}

fn rechecked(state: &mut AppState, page: Page<model::Playlist>) -> Vec<Effect> {
    if !recheck_holds(state) {
        return vec![];
    }
    remember(state, false);
    let changed = update_playlists(state, page);
    recheck_done(state, changed);
    vec![]
}

fn recheck_done(state: &mut AppState, changed: bool) {
    set_notice(state, "↻", if changed { "Updated" } else { "Nothing changed" }.into());
}

/// The list `:refresh` asked about: its songs are read again if they changed.
fn rechecked_list(state: &mut AppState, uri: Uri, now: Option<model::Playlist>) -> Vec<Effect> {
    if !recheck_holds(state) {
        return vec![];
    }
    let Some(now) = now else { return fail(state, "This playlist isn't in your library any more.") };
    let on_screen = state.active_context.as_ref() == Some(&uri);
    if on_screen {
        remember(state, false);
    }
    let now = update_playlist(state, now);
    // Also when it changed before and couldn't be read then.
    if !state.track_cache.is_outdated(&uri) && !(on_screen && state.tracks.items.is_empty() && now.track_count > 0) {
        recheck_done(state, false);
        return vec![];
    }
    start_update(state, uri)
}

/// Its row follows, as returned; if its songs changed, they're read again when opened.
fn update_playlist(state: &mut AppState, mut new: model::Playlist) -> model::Playlist {
    /// Beyond this a new length costs too many calls for the few minutes it's off.
    const LENGTH_AGAIN_MAX: u32 = 100;
    let Some(row) = state.playlists.items.iter_mut().find(|p| p.uri == new.uri) else {
        state.track_cache.outdate(&new.uri); // nothing to compare it with
        return new;
    };
    let same = new.version.is_some() && row.version == new.version;
    if same {
        // An opened list counted only the songs that are available.
        new.track_count = row.track_count;
    }
    let old = std::mem::replace(row, new.clone());
    if !same {
        state.track_cache.outdate(&new.uri);
        // It changed again: what was read of it is old too.
        state.updates.iter_mut().filter(|u| u.uri == new.uri).for_each(Update::restart);
        // An edit made here moved the count and the length already.
        if old.track_count != new.track_count && new.track_count <= LENGTH_AGAIN_MAX {
            state.playlist_lengths.remove(&new.uri);
        }
    }
    new
}

/// The playlists as they are now, the cursor kept on its row. True if any changed.
fn update_playlists(state: &mut AppState, page: Page<model::Playlist>) -> bool {
    let old = state.playlists.items.clone();
    let items: Vec<_> = page.items.into_iter().map(|new| update_playlist(state, new)).collect();
    let row = state.playlists.selected;
    let at = items.iter().position(|p| old.get(row).is_some_and(|on| on.uri == p.uri));
    let changed = items != old;
    state.playlists = Paged { selected: at.unwrap_or(row), ..Default::default() };
    state.playlists.absorb(Page { items, ..page });
    onto_shown(&mut state.playlists, &state.lib_filters[LibraryMode::Playlists.index()]);
    changed
}

fn show_cached(state: &mut AppState, hit: CachedTracks) {
    state.tracks_duration = hit.duration;
    state.tracks = hit.into();
}

/// An album or artist opened, when nothing here says whether it's saved or
/// followed: one check.
fn check_saved(state: &mut AppState, uri: &str) -> Option<Effect> {
    if !["spotify:album:", "spotify:artist:", "spotify:track:"].iter().any(|kind| uri.starts_with(kind)) {
        return None;
    }
    (state.library_says(uri).is_none() && state.checking.insert(uri.to_string()))
        .then(|| Effect::CheckSaved { uri: uri.to_string() })
}

/// Save the current track list (and its cursor) to the cache. Search results
/// are a throwaway context and aren't kept, except by `:go`.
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
            return vec![Effect::FetchTracks { context: ctx, offset: state.tracks.next_offset() }];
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
    let confirmed = state.confirm.take().map(|(uri, _)| uri);
    if let Some(cmd) = filter::parse(&line) {
        return match cmd {
            Ok(cmd) => filter::apply(state, cmd),
            Err(usage) => {
                set_error(state, usage);
                vec![]
            }
        };
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        return vec![];
    }
    if CHANGES.contains(&parts[0]) {
        if let Some(why) = change_refused(state) {
            return fail(state, why);
        }
    }
    match parts[0] {
        "new" if parts.len() > 1 => {
            let name = parts[1..].join(" ");
            send_change(state, Effect::CreatePlaylist { name })
        }
        "new" => {
            set_error(state, "Usage: :new <playlist name>".into());
            vec![]
        }
        "vol" | "volume" => match parts.get(1).and_then(|v| v.parse::<u8>().ok()) {
            Some(v) => {
                state.playback.volume = v.min(100);
                vec![Effect::SetVolume(state.playback.volume)]
            }
            None => {
                set_error(state, "Usage: :vol <0-100>".into());
                vec![]
            }
        },
        "play" | "pause" => {
            // Offline, the choice waits in `resume_on_reconnect`.
            let online = state.connection == Connection::Online;
            let playing = if online { state.playback.is_playing } else { state.resume_on_reconnect };
            if playing == (parts[0] == "play") {
                vec![]
            } else {
                apply_action(state, Action::TogglePlay)
            }
        }
        "shuffle" => apply_action(state, Action::ToggleShuffle),
        "repeat" => apply_action(state, Action::CycleRepeat),
        "quit" | "q" => quit(state),
        "remove" => {
            let fx = remove_command(state, &parts[1..].join(" "), confirmed);
            if state.confirm.is_some() {
                // Enter is judged alone, so confirming a pasted name works.
                state.typing = Typing::default();
                state.overlay = Overlay::Command { input: line };
            }
            fx
        }
        "settings" if parts.len() > 1 => fail(state, "Usage: :settings (no arguments)"),
        "settings" => open_settings(state),
        "refresh" if parts.len() > 1 => fail(state, "Usage: :refresh (no arguments)"),
        "refresh" => refresh_command(state),
        "add" => add_command(state, &parts[1..].join(" ")),
        cmd if cmd == "go" || cmd.starts_with("go:") => go_command(state, &line),
        cmd @ ("like" | "save" | "follow") => {
            if parts.len() > 1 {
                set_error(state, format!("Usage: :{cmd} (no arguments)"));
                return vec![];
            }
            library_command(state, cmd)
        }
        _ => {
            set_error(state, format!("Unknown command: :{line}"));
            vec![]
        }
    }
}

/// Initial load fired once at startup — lazy per section.
pub fn bootstrap_effects(state: &mut AppState, initial_context: Option<String>) -> Vec<Effect> {
    state.playlists.loading = true;
    // Only playlists are shown in the library pane, so that's all we fetch.
    let mut effects = vec![Effect::FetchPlaylists { offset: 0 }];
    if let Some(ctx) = initial_context {
        state.active_context = Some(ctx.clone());
        state.tracks.loading = true;
        effects.push(Effect::FetchTracks { context: ctx, offset: 0 });
    }
    once(state, effects)
}

/// Between two `:refresh`.
const REFRESH_EVERY: Duration = Duration::from_secs(30);

/// `:refresh`: ask again for what the active panel couldn't load, or whether
/// the playlists or songs it shows changed in another app.
fn refresh_command(state: &mut AppState) -> Vec<Effect> {
    let (loading, failed) = match (state.focus, &state.view) {
        (Pane::Library, _) => match state.lib_mode {
            LibraryMode::Playlists => (state.playlists.loading, state.playlists.failed),
            LibraryMode::Artists => (state.artists.loading, state.artists.failed),
            LibraryMode::Albums => (state.albums.loading, state.albums.failed),
        },
        (Pane::Tracks, View::Tracks) => (state.tracks.loading, state.tracks.failed),
        (Pane::Tracks, View::Artist(page)) => (page.shown().is_some_and(|list| list.loading), !page.shown_read()),
        (Pane::Tracks, View::Settings(_)) => (false, false),
    };
    // A list of the user's own may have changed in another app.
    let songs = state.active_context.clone().filter(|_| state.focus == Pane::Tracks);
    let recheck = match (&songs, &state.view) {
        (None, _) => state.focus == Pane::Library && state.lib_mode == LibraryMode::Playlists,
        (Some(uri), View::Tracks) => uri == model::LIKED_URI || uri.starts_with("spotify:playlist:"),
        _ => false,
    };
    if loading || songs.as_ref().is_some_and(|uri| updating(state, uri)) || state.recheck.is_some() {
        return fail(state, "It's still loading.");
    }
    if !failed && recheck && state.changing {
        return fail(state, STILL_CHANGING);
    }
    if !failed && !recheck {
        return fail(state, "This panel loaded fine, so there's nothing to refresh.");
    }
    if let Some(left) = state.refreshed_at.and_then(|at| REFRESH_EVERY.checked_sub(at.elapsed())) {
        return fail(state, &format!("You can refresh again in {}s.", left.as_secs() + 1));
    }
    state.refreshed_at = Some(Instant::now());
    if !failed {
        state.recheck = Some(Recheck::default());
        return vec![match songs {
            Some(uri) => Effect::RecheckList { uri },
            None => Effect::RecheckPlaylists,
        }];
    }
    match (state.focus, &state.view) {
        // Switching to a list that failed asks for it again.
        (Pane::Library, _) => apply_action(state, Action::SetLibraryMode(state.lib_mode)),
        (Pane::Tracks, View::Artist(_)) => load_releases(state),
        (Pane::Tracks, View::Tracks) => {
            let Some(context) = state.active_context.clone() else { return vec![] };
            state.tracks.loading = true;
            vec![Effect::FetchTracks { context, offset: 0 }]
        }
        (Pane::Tracks, View::Settings(_)) => vec![],
    }
}

/// `:like` `:save` `:follow`: one call, none when the lists here already show
/// it's done.
fn library_command(state: &mut AppState, cmd: &str) -> Vec<Effect> {
    let edit = match cmd {
        "like" => song_target(state).map(Edit::Like).ok_or("Pick a song, or play one."),
        "save" => album_target(state).map(Edit::Save).ok_or("Open an album, or pick one on an artist page."),
        _ => open_artist_page(state).map(Edit::Follow).ok_or("Open an artist page to follow."),
    };
    match edit {
        // Liked already, further down the list than what's loaded? Liking it again would miscount.
        Ok(Edit::Like(t)) if t.uri.starts_with("spotify:track:") && liked_says(state, &t.uri).is_none() => {
            check_first(state, Edit::Like(t))
        }
        Ok(edit) => send_edit(state, edit),
        Err(msg) => fail(state, msg),
    }
}

/// `:remove` alone takes what's under the cursor in the active panel, or the
/// album that's open;
/// `album:<name>` and the like what has that name, wherever the cursor is; any
/// other words are the full name of a playlist. Only what the user added can go.
fn remove_command(state: &mut AppState, words: &str, confirmed: Option<Uri>) -> Vec<Effect> {
    let target = match lookup::parse(words) {
        Some(Err(usage)) => Err(usage.into()),
        Some(Ok(Request::Album(name))) => return look_up(state, Added::Albums, name),
        Some(Ok(Request::Artist(name))) => return look_up(state, Added::Artists, name),
        Some(Ok(Request::Song { name, list })) => match song_list(state, list) {
            Ok(list) => return look_up(state, Added::Songs(list), name),
            Err(msg) => Err(msg),
        },
        None if words.is_empty() => under_cursor(state),
        None => playlist_named(state, words).map(Edit::Remove),
    };
    let edit = match target {
        Ok(edit) => edit,
        Err(msg) => return fail(state, &msg),
    };
    match edit {
        Edit::Remove(p) if p.uri == model::LIKED_URI => fail(state, "Liked Songs can't be removed."),
        // The one change nothing here can undo.
        Edit::Remove(p) if confirmed.as_ref() != Some(&p.uri) => {
            let verb = if p.owned { "delete" } else { "remove" };
            let prompt = format!("Press Enter again to {verb} “{}”, or Esc to cancel.", p.name);
            state.confirm = Some((p.uri.clone(), prompt));
            vec![]
        }
        Edit::Unsave(album) => match state.library_says(&album.uri) {
            Some(true) => send_edit(state, Edit::Unsave(album)),
            Some(false) => fail(state, &not_saved(&album.name)),
            None => check_first(state, Edit::Unsave(album)),
        },
        _ => send_edit(state, edit),
    }
}

/// The list `:remove song:<name>` looks in: Liked Songs, or the user's own
/// playlist named after `in:`.
fn song_list(state: &AppState, name: Option<&str>) -> Result<model::Playlist, String> {
    let liked = || model::Playlist {
        uri: model::LIKED_URI.into(),
        name: "Liked Songs".into(),
        track_count: 0,
        owned: true,
        version: None,
    };
    let Some(name) = name else { return Ok(liked()) };
    let list = playlist_named(state, name)?;
    if list.owned {
        Ok(list)
    } else {
        Err(format!("“{}” isn't your playlist, so you can't remove its songs.", list.name))
    }
}

/// Find something added by name: in the list loaded here if all of it is, else
/// the effect reads it from disk or Spotify.
fn look_up(state: &mut AppState, among: Added, name: &str) -> Vec<Effect> {
    fn whole<T>(list: &Paged<T>) -> bool {
        settled(list) && !list.has_more()
    }
    let lookup = Lookup { among, name: name.to_string() };
    let found = match &lookup.among {
        Added::Albums => whole(&state.albums).then(|| lookup.albums(&state.albums.items)),
        Added::Artists => whole(&state.artists).then(|| lookup.artists(&state.artists.items)),
        Added::Songs(list) if state.active_context.as_deref() == Some(list.uri.as_str()) => {
            whole(&state.tracks).then(|| lookup.songs(&state.tracks.items, list))
        }
        Added::Songs(list) => state
            .track_cache
            .fresh(&list.uri)
            .filter(|c| c.items.len() as u32 >= c.total)
            .map(|c| lookup.songs(&c.items, list)),
    };
    if let Some(found) = found {
        return remove_found(state, &lookup, found);
    }
    send_change(state, Effect::ReadAdded(lookup))
}

/// A list read whole stays, so the next lookup, or opening it, costs nothing.
fn keep_list(state: &mut AppState, lookup: &Lookup, all: Listed) -> Vec<Effect> {
    fn page<T>(items: Vec<T>) -> Page<T> {
        Page { offset: 0, total: items.len() as u32, skipped: 0, items }
    }
    match all {
        Listed::Albums(all) if !state.albums.loading => {
            let selected = std::mem::take(&mut state.albums).selected;
            let fx = apply_action(state, Action::LoadedAlbums(page(all)));
            state.albums.selected = selected.min(state.albums.items.len().saturating_sub(1));
            fx
        }
        Listed::Artists(all) if !state.artists.loading => {
            let selected = std::mem::take(&mut state.artists).selected;
            let fx = apply_action(state, Action::LoadedArtists(page(all)));
            state.artists.selected = selected.min(state.artists.items.len().saturating_sub(1));
            fx
        }
        Listed::Songs(all) => {
            let Added::Songs(list) = &lookup.among else { return vec![] };
            let duration = all.iter().map(|t| t.duration).sum();
            let mut songs = Paged::default();
            songs.absorb(page(all));
            let last = songs.items.len().saturating_sub(1);
            if state.active_context.as_deref() != Some(list.uri.as_str()) {
                songs.selected = state.track_cache.peek(&list.uri).map_or(0, |c| c.selected).min(last);
                state.track_cache.put(&list.uri, &songs, duration, true);
            } else if settled(&state.tracks) {
                songs.selected = state.tracks.selected.min(last);
                state.tracks = songs;
                state.tracks_duration = duration;
                remember(state, true);
            }
            vec![]
        }
        _ => vec![],
    }
}

/// One match goes; none, or more than one, removes nothing and says so.
fn remove_found(state: &mut AppState, lookup: &Lookup, mut found: Vec<Edit>) -> Vec<Effect> {
    match found.len() {
        0 => fail(state, &lookup.not_found()),
        1 => send_edit(state, found.remove(0)),
        _ => fail(state, &lookup.several(&found)),
    }
}

/// What `:remove` alone takes: the row, song or card under the cursor in the
/// active panel. An album's songs aren't the user's to remove, so inside one
/// it's the album; and an empty playlist has no song to take, so it's the
/// playlist.
fn under_cursor(state: &AppState) -> Result<Edit, String> {
    let picked = match (state.focus, &state.view) {
        (Pane::Library, _) => {
            let filter = state.lib_filter();
            match state.lib_mode {
                LibraryMode::Playlists => state.playlists.picked(filter).cloned().map(Edit::Remove),
                LibraryMode::Albums => state.albums.picked(filter).cloned().map(Edit::Unsave),
                LibraryMode::Artists => state.artists.picked(filter).cloned().map(Edit::Unfollow),
            }
        }
        (Pane::Tracks, View::Artist(_)) => album_target(state).map(Edit::Unsave),
        (Pane::Tracks, View::Tracks) => match state.active_context.as_deref() {
            Some(open) if open.starts_with("spotify:album:") => album_target(state).map(Edit::Unsave),
            Some(open) => {
                // Still loading or failed isn't empty.
                let empty = state.tracks.items.is_empty() && !state.tracks.loading && !state.tracks.failed;
                match state.playlists.items.iter().find(|p| empty && p.uri == open) {
                    Some(p) => Some(Edit::Remove(p.clone())),
                    None => Some(song_out_of(state, open)?),
                }
            }
            None => None,
        },
        (Pane::Tracks, View::Settings(_)) => None,
    };
    picked.ok_or_else(|| "Put the cursor on what to remove first.".into())
}

/// The song under the cursor, out of the list that's open.
fn song_out_of(state: &AppState, open: &str) -> Result<Edit, String> {
    let track = picked_song(state).ok_or("Put the cursor on a song first.")?;
    if open == model::LIKED_URI {
        return Ok(Edit::Unlike(track));
    }
    match state.playlists.items.iter().find(|p| p.uri == open && p.owned) {
        Some(p) => Ok(Edit::TakeOut { playlist: p.clone(), track }),
        None => Err(format!(
            "“{}” isn't in a list of yours here. Open Liked Songs or your own playlist to remove it.",
            track.title
        )),
    }
}

/// Deleting can't be undone here, so part of a name or a shared one isn't enough.
fn playlist_named(state: &AppState, name: &str) -> Result<model::Playlist, String> {
    let wanted = plain(name);
    match &playlists_where(state, |n| n == wanted)[..] {
        _ if !settled(&state.playlists) => Err(NOT_LOADED.into()),
        [] => Err(format!("No playlist named “{name}”.")),
        [p] => Ok(p.clone()),
        many => {
            Err(format!("{} playlists are named “{name}”. Put the cursor on the one you mean instead.", many.len()))
        }
    }
}

/// Nothing here can tell, so Spotify is asked and the change waits for it.
fn check_first(state: &mut AppState, edit: Edit) -> Vec<Effect> {
    let uri = edit.uri().to_string();
    state.changing = true;
    state.pending_check = Some(edit);
    // The page may have asked already: then its answer serves.
    check_saved(state, &uri).into_iter().collect()
}

/// The check a change waited for is in. Only what was added can be removed, and
/// only what wasn't is added (`send_edit` says so otherwise).
fn change_checked(state: &mut AppState, uri: &str) -> Vec<Effect> {
    let Some(edit) = state.pending_check.take_if(|e| e.uri() == uri) else {
        return vec![];
    };
    state.changing = false;
    match (edit, state.library_says(uri)) {
        (Edit::Like(t), Some(_)) => send_edit(state, Edit::Like(t)),
        (Edit::Like(_), None) => fail(state, "Couldn't check your Liked Songs, so nothing was liked. Try again."),
        (Edit::Unsave(album), Some(false)) => fail(state, &not_saved(&album.name)),
        (edit, Some(true)) => send_edit(state, edit),
        _ => fail(state, "Couldn't check your library, so nothing was removed. Try again."),
    }
}

/// Whether a song is liked, as far as anything here says: `None` when Liked
/// Songs isn't all here, so it could be further down.
fn liked_says(state: &AppState, uri: &str) -> Option<bool> {
    if let Some(liked) = state.saved.get(uri) {
        return Some(*liked);
    }
    let (songs, whole) = if state.active_context.as_deref() == Some(model::LIKED_URI) {
        let l = &state.tracks;
        (&l.items, !l.loading && !l.failed && !l.has_more() && l.skipped == 0)
    } else {
        let kept = state.track_cache.peek(model::LIKED_URI)?;
        (&kept.items, kept.items.len() as u32 >= kept.total && kept.skipped == 0)
    };
    if songs.iter().any(|t| t.uri == uri) {
        Some(true)
    } else {
        whole.then_some(false)
    }
}

fn not_saved(album: &str) -> String {
    format!("“{album}” isn't in your albums, so there's nothing to remove.")
}

fn open_artist_page(state: &AppState) -> Option<model::Artist> {
    match &state.view {
        View::Artist(p) => Some(model::Artist { uri: p.uri.clone(), name: p.name.clone() }),
        View::Tracks | View::Settings(_) => None,
    }
}

/// `:add <playlist>`: the song under the cursor in `[2]`, to the playlist with
/// that name, or the only one whose name starts with it. Any case.
fn add_command(state: &mut AppState, name: &str) -> Vec<Effect> {
    if name.is_empty() {
        return fail(state, "Usage: :add <playlist name>");
    }
    let Some(track) = picked_song(state) else {
        return fail(state, "Put the cursor on a song first.");
    };
    if !settled(&state.playlists) {
        return fail(state, NOT_LOADED);
    }
    let wanted = plain(name);
    let mut found = playlists_where(state, |n| n == wanted);
    let exact = !found.is_empty();
    if !exact {
        found = playlists_where(state, |n| n.starts_with(&wanted));
    }
    // Liked Songs has its own command, so it never stands in another's way.
    if found.len() > 1 {
        found.retain(|p| p.uri != model::LIKED_URI);
    }
    match &found[..] {
        [] => fail(state, &format!("No playlist starts with “{name}”.")),
        [p] if p.uri == model::LIKED_URI => fail(state, "Use :like to add to Liked Songs."),
        [p] => send_edit(state, Edit::Add { playlist: p.clone(), track }),
        many if exact => fail(state, &format!("{} playlists are named “{name}”.", many.len())),
        many => {
            let names: Vec<&str> = many.iter().take(3).map(|p| p.name.as_str()).collect();
            let more = if many.len() > 3 { " …" } else { "" };
            fail(state, &format!("Which one? {}{more}", names.join(", ")))
        }
    }
}

const NOT_LOADED: &str = "Your playlists haven't loaded yet.";

fn playlists_where(state: &AppState, is: impl Fn(&str) -> bool) -> Vec<model::Playlist> {
    state.playlists.items.iter().filter(|p| is(&plain(&p.name))).cloned().collect()
}

fn send_edit(state: &mut AppState, edit: Edit) -> Vec<Effect> {
    if let Some(msg) = already_done(state, &edit) {
        set_notice(state, edit_icon(&edit), msg);
        return vec![];
    }
    send_change(state, Effect::Edit(edit))
}

const STILL_CHANGING: &str = "One change at a time: the last one is still on its way.";

/// The commands that write to the user's library, one item each.
const CHANGES: [&str; 6] = ["like", "save", "follow", "add", "remove", "new"];

/// Pasted or scripted, only the first change goes out, however far apart they
/// come: it goes by how the command was typed, so there's no wait to outlast.
fn change_refused(state: &mut AppState) -> Option<&'static str> {
    let machine = state.typing.by_machine();
    let batch = std::mem::replace(&mut state.batch, machine);
    if machine && batch {
        return Some("Only the first command of a batch is sent. Type the next one by hand.");
    }
    state.changing.then_some(STILL_CHANGING)
}

fn send_change(state: &mut AppState, change: Effect) -> Vec<Effect> {
    state.changing = true;
    vec![change]
}

/// At once, unless a library change is on its way: that would be lost. Asked
/// again, it doesn't wait.
fn quit(state: &mut AppState) -> Vec<Effect> {
    if state.changing && state.quitting.is_none() {
        state.quitting = Some(Instant::now());
        set_notice(state, "…", "Finishing your last change. Press Ctrl+C to quit now.".into());
    } else {
        state.should_quit = true;
    }
    vec![]
}

fn fail(state: &mut AppState, msg: &str) -> Vec<Effect> {
    set_error(state, msg.into());
    vec![]
}

/// The song picked in the track list in `[2]`, else the one playing.
fn song_target(state: &AppState) -> Option<Track> {
    picked_song(state).or_else(|| state.playback.track.clone())
}

/// The song under the cursor, with `[2]` focused on a track list.
fn picked_song(state: &AppState) -> Option<Track> {
    (state.focus == Pane::Tracks && matches!(state.view, View::Tracks))
        .then(|| state.tracks.picked(&state.tracks_filter).cloned())
        .flatten()
}

/// The card picked on an artist page, or the album open in `[2]`.
fn album_target(state: &AppState) -> Option<model::Album> {
    match &state.view {
        View::Artist(page) => {
            let r = page.shown()?.items.get(*page.choices().get(page.selected)?)?;
            Some(model::Album {
                uri: r.uri.clone(),
                name: r.name.clone(),
                artist: page.name.clone(),
                cover_url: r.cover_url.clone(),
                track_count: Some(r.track_count),
            })
        }
        View::Tracks => {
            let uri = state.active_context.clone().filter(|c| c.starts_with("spotify:album:"))?;
            let first = state.tracks.items.first();
            Some(model::Album {
                name: state.context_name(&uri).or_else(|| first.map(|t| t.album.clone())).unwrap_or_default(),
                artist: first.map(|t| t.artist_line()).unwrap_or_default(),
                cover_url: first.and_then(|t| t.cover_url.clone()),
                track_count: Some(state.tracks.total),
                uri,
            })
        }
        View::Settings(_) => None,
    }
}

/// The loaded lists already show the addition is done. Removals only ever
/// start from something that's there.
fn already_done(state: &AppState, edit: &Edit) -> Option<String> {
    let holds = |list: &str, track: &Track| {
        let loaded = if state.active_context.as_deref() == Some(list) {
            Some(&state.tracks.items)
        } else {
            state.track_cache.peek(list).map(|c| &c.items)
        };
        loaded.is_some_and(|items| items.iter().any(|i| i.uri == track.uri))
    };
    match edit {
        Edit::Like(t) => {
            (liked_says(state, &t.uri) == Some(true)).then(|| format!("“{}” is already in Liked Songs", t.title))
        }
        Edit::Save(a) => state.in_library(&a.uri).then(|| format!("“{}” is already in your library", a.name)),
        Edit::Follow(a) => state.in_library(&a.uri).then(|| format!("Already following {}", a.name)),
        // Not among those loaded, the effect checks disk, then Spotify.
        Edit::Add { playlist, track } => holds(&playlist.uri, track).then(|| already_in(track, playlist)),
        Edit::Unlike(_) | Edit::Unsave(_) | Edit::Unfollow(_) | Edit::Remove(_) | Edit::TakeOut { .. } => None,
    }
}

fn already_in(track: &Track, playlist: &model::Playlist) -> String {
    format!("“{}” is already in {}", track.title, playlist.name)
}

fn edit_icon(edit: &Edit) -> &'static str {
    match edit {
        Edit::Like(_) => "♥",
        Edit::Unlike(_) => "♡",
        Edit::Save(_) | Edit::Add { .. } => "+",
        Edit::Unsave(_) | Edit::Remove(_) | Edit::TakeOut { .. } => "−",
        Edit::Follow(_) => "✓",
        Edit::Unfollow(_) => "✕",
    }
}

/// The call went through: the lists in memory follow, no refetch.
fn edited(state: &mut AppState, edit: Edit) -> Vec<Effect> {
    state.changing = false;
    edited_during_recheck(state);
    let saved = match &edit {
        Edit::Save(_) | Edit::Follow(_) | Edit::Like(_) => Some(true),
        Edit::Unsave(_) | Edit::Unfollow(_) | Edit::Unlike(_) => Some(false),
        _ => None,
    };
    if let Some(saved) = saved {
        state.saved.insert(edit.uri().to_string(), saved);
    }
    shift_queue(state, &edit);
    let icon = edit_icon(&edit);
    let mut fx = vec![];
    let msg = match edit {
        Edit::Like(t) => {
            let msg = format!("Liked “{}”", t.title);
            edit_list(state, model::LIKED_URI, t.duration, 1, |list, _| {
                add_top(list, t.clone());
                1
            });
            msg
        }
        Edit::Unlike(t) => {
            edit_list(state, model::LIKED_URI, t.duration, -1, |list, filter| {
                -drop_items(list, filter, |i| i.uri == t.uri)
            });
            format!("Removed “{}” from Liked Songs", t.title)
        }
        Edit::TakeOut { playlist, track: t } => {
            edit_list(state, &playlist.uri, t.duration, -1, |list, filter| {
                -drop_items(list, filter, |i| i.uri == t.uri)
            });
            format!("Removed “{}” from {}", t.title, playlist.name)
        }
        Edit::Remove(p) => {
            if settled(&state.playlists) {
                drop_items(&mut state.playlists, &state.lib_filters[LibraryMode::Playlists.index()], |i| {
                    i.uri == p.uri
                });
            }
            // It was on screen: back to the list the app starts on.
            if state.active_context.as_deref() == Some(p.uri.as_str()) {
                state.back.clear();
                fx = open_list(state, model::LIKED_URI.into());
            }
            // Esc can't lead back to it.
            state.back.retain(|u| *u != p.uri);
            state.playing_back.retain(|u| *u != p.uri);
            state.track_cache.remove(&p.uri);
            state.updates.retain(|u| u.uri != p.uri);
            state.playlist_lengths.remove(&p.uri);
            format!("Removed “{}”", p.name)
        }
        Edit::Add { playlist, track } => {
            let msg = format!("Added “{}” to {}", track.title, playlist.name);
            edit_list(state, &playlist.uri, track.duration, 1, |list, _| {
                add_end(list, track.clone());
                1
            });
            msg
        }
        Edit::Save(a) => {
            let name = a.name.clone();
            if takes_new(&state.albums, state.lib_mode == LibraryMode::Albums) {
                state.albums.about_to_change();
                add_top(&mut state.albums, a);
            }
            format!("Saved “{name}” to your library")
        }
        Edit::Unsave(a) => {
            if !state.albums.items.is_empty() {
                state.albums.about_to_change();
                drop_items(&mut state.albums, &state.lib_filters[LibraryMode::Albums.index()], |i| i.uri == a.uri);
            }
            format!("Removed “{}” from your library", a.name)
        }
        Edit::Follow(a) => {
            let name = a.name.clone();
            // Followed artists page by the last one's id, so no page on its way moves.
            if takes_new(&state.artists, state.lib_mode == LibraryMode::Artists) {
                add_top(&mut state.artists, a);
            }
            format!("Following {name}")
        }
        Edit::Unfollow(a) => {
            if !state.artists.items.is_empty() {
                drop_items(&mut state.artists, &state.lib_filters[LibraryMode::Artists.index()], |i| i.uri == a.uri);
            }
            format!("Unfollowed {}", a.name)
        }
    };
    set_notice(state, icon, msg);
    fx
}

/// The queue keeps playing the songs it has, but a song added to or taken from
/// its list on Spotify moves where its next page starts.
fn shift_queue(state: &mut AppState, edit: &Edit) {
    let (list, gone) = match edit {
        Edit::Like(_) => (model::LIKED_URI, None),
        Edit::Unlike(t) => (model::LIKED_URI, Some(&t.uri)),
        Edit::TakeOut { playlist, track } => (playlist.uri.as_str(), Some(&track.uri)),
        _ => return,
    };
    if state.playing_context.as_deref() != Some(list) {
        return;
    }
    state.play_queue.about_to_change();
    let by = match gone {
        None => 1, // on top
        Some(uri) => {
            // The list as edited here has Spotify's order; the queue may be older.
            let now = if state.active_context.as_deref() == Some(list) {
                &state.tracks.items
            } else {
                state.track_cache.peek(list).map_or(&state.play_queue.items, |c| &c.items)
            };
            let read = state.play_queue.next_offset() as usize;
            -(now.iter().take(read).filter(|t| t.uri == *uri).count() as i32)
        }
    };
    state.play_queue.skipped += by;
}

/// Edit a track list in place: on screen, or its cached copy. `change` says by
/// how many songs the list grew; `unseen` stands in when none was edited, and
/// a copy that didn't hold the song is dropped (the next open reads it again).
fn edit_list(
    state: &mut AppState,
    uri: &str,
    song: Duration,
    unseen: i32,
    change: impl Fn(&mut Paged<Track>, &str) -> i32,
) {
    let length = |list: &Paged<Track>| list.items.iter().map(|t| t.duration).sum::<Duration>();
    let open = state.active_context.as_deref() == Some(uri);
    if open {
        state.tracks.about_to_change();
    }
    if let Some(Update { new, .. }) = state.updates.iter_mut().find(|u| u.uri == uri) {
        new.about_to_change();
        if !new.items.is_empty() {
            change(new, "");
        }
    }
    let seen = if open && !state.tracks.items.is_empty() {
        let delta = change(&mut state.tracks, &state.tracks_filter);
        state.tracks_duration = length(&state.tracks);
        remember(state, false);
        // An emptied list isn't remembered, so its old copy has to go.
        if state.tracks.items.is_empty() {
            state.track_cache.remove(uri);
        }
        Some(delta)
    } else {
        let kept = state.track_cache.peek(uri).filter(|_| !open).cloned();
        let edited = kept.map(|c| {
            let mut list = Paged::from(c);
            (change(&mut list, ""), list)
        });
        match edited {
            Some((delta, list)) if delta != 0 => {
                state.track_cache.put(uri, &list, length(&list), false);
                Some(delta)
            }
            _ => {
                state.track_cache.remove(uri);
                None
            }
        }
    };
    let delta = seen.unwrap_or(unseen);
    if let Some(row) = state.playlists.items.iter_mut().find(|p| p.uri == uri) {
        row.track_count = row.track_count.saturating_add_signed(delta);
    }
    // A known length follows, with no call to read it again. Unseen, a removed
    // song may have had copies, so that one is read.
    let known = state.playlist_lengths.get(uri).copied().flatten();
    state.playlist_lengths.remove(uri);
    if let Some(length) = known.filter(|_| seen.is_some() || delta > 0) {
        let songs = song * delta.unsigned_abs();
        let length = if delta < 0 { length.saturating_sub(songs) } else { length + songs };
        state.playlist_lengths.put(uri, Some(length));
    }
}

/// Under Liked Songs, which stays first; the cursor kept on its item.
fn add_playlist(state: &mut AppState, p: model::Playlist) {
    let list = &mut state.playlists;
    if !settled(list) {
        return;
    }
    let at = usize::from(list.items[0].uri == model::LIKED_URI);
    if list.selected >= at {
        list.selected += 1;
    }
    list.items.insert(at, p);
    list.total += 1;
}

/// Only what waited for this request stops waiting; the rest is still on its way.
fn request_failed(state: &mut AppState, effect: &Effect) {
    match effect {
        Effect::FetchPlaylists { .. } => state.playlists.load_failed(),
        Effect::RecheckPlaylists | Effect::RecheckList { .. } => state.recheck = None,
        // Still marked as changed, so `:refresh` or opening it reads it.
        Effect::UpdateTracks { context, .. } => state.updates.retain(|u| u.uri != *context),
        Effect::FetchArtists { .. } => state.artists.load_failed(),
        Effect::FetchAlbums { .. } => state.albums.load_failed(),
        Effect::FetchTracks { context, offset } => {
            state.fetching.remove(&(context.clone(), *offset));
            if state.active_context.as_ref() == Some(context) {
                state.tracks.load_failed();
                state.go_to_song = None;
            }
            if state.playing_context.as_ref() == Some(context) {
                state.play_queue.load_failed();
                // The song ended waiting for this page, so nothing plays now.
                if std::mem::take(&mut state.pending_advance) && state.deck == Deck::Empty {
                    state.playback.is_playing = false;
                }
            }
            state.pending_album.take_if(|(uri, _)| uri == context);
        }
        Effect::FetchReleases { uri, group, .. } => {
            if let Some(page) = artist_page_mut(state, uri) {
                page.stop_loading(*group);
            }
        }
        Effect::Search { query: q, cat, .. } => {
            if let Overlay::Search { category, query, results, loading_more, .. } = &mut state.overlay {
                if category == cat && search_terms(query) == *q {
                    *loading_more = false;
                    if matches!(results, Loadable::Loading) {
                        *results = Loadable::Failed;
                    }
                }
            }
        }
        Effect::Edit(_) | Effect::CreatePlaylist { .. } | Effect::ReadAdded(_) => state.changing = false,
        Effect::FetchCover { url } => {
            batch_reply(state, url, true);
            state.cover_asks.insert(url.clone(), true);
        }
        Effect::CheckSaved { uri } => {
            state.checking.remove(uri);
            if state.pending_check.take_if(|e| e.uri() == uri).is_some() {
                state.changing = false;
            }
        }
        _ => {}
    }
}

/// Whether a new row can join a library list: it holds some, or it's the one on
/// screen, read and found empty. Any other empty list is read when switched to.
fn takes_new<T>(list: &Paged<T>, on_screen: bool) -> bool {
    !list.items.is_empty() || (on_screen && !list.loading && !list.failed)
}

/// Loaded and no page on its way: an edit in place can't clash with one
/// arriving at the old offset.
fn settled<T>(list: &Paged<T>) -> bool {
    !list.items.is_empty() && !list.loading
}

/// New at the top, the cursor kept on the item it was on.
fn add_top<T>(list: &mut Paged<T>, item: T) {
    if !list.items.is_empty() {
        list.selected += 1;
    }
    list.items.insert(0, item);
    list.total += 1;
}

/// Partly loaded, the last page brings the item.
fn add_end<T>(list: &mut Paged<T>, item: T) {
    if !list.has_more() {
        list.items.push(item);
    }
    list.total += 1;
}

/// Drop every match and say how many. The cursor stays on its item, else goes
/// to the next one the filter shows, or the last.
fn drop_items<T: filter::Named>(list: &mut Paged<T>, filter: &str, is: impl Fn(&T) -> bool) -> i32 {
    let above = list.items.iter().take(list.selected).filter(|i| is(i)).count();
    let before = list.items.len();
    list.items.retain(|i| !is(i));
    let dropped = before - list.items.len();
    list.total = list.total.saturating_sub(dropped as u32);
    list.selected -= above;
    onto_shown(list, filter);
    dropped as i32
}

/// The cursor on a row the filter shows: its own, else the next one, else the last.
fn onto_shown<T: filter::Named>(list: &mut Paged<T>, filter: &str) {
    let hits = list.matching(filter);
    let next = hits.iter().find(|&&i| i >= list.selected).or(hits.last());
    list.selected = next.copied().unwrap_or(0);
}
