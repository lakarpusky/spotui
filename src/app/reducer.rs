//! The reducer: the only place `AppState` mutates. Pure and synchronous — it
//! takes an Action, updates state, and returns Effects for the runtime to
//! perform. No awaits, no I/O, no framework types.

use crate::app::action::Edit;
use crate::app::model::{Loadable, Uri};
use crate::app::nav::cursor::{cursor, move_selection, page_in, rest_then_page, searching};
use crate::app::nav::open::{
    activate, artist_page_mut, back_to_list, change_setting, clamp_artist_cursor, close_settings, go_to_playing,
    load_releases, open_artist, play_artist_release, read_to_sort,
};
use crate::app::nav::{ArtistPage, LibraryMode, Overlay, Pane, Screen};
use crate::app::player::transport::{
    advance, connection_changed, play_album, preload_next, reload, skip, song_unavailable, start_track,
};
use crate::app::player::Transport;
use crate::app::reducer::background::{next_background, playlist_length_page};
use crate::app::reducer::commands::submit_command;
use crate::app::reducer::covers::{batch_reply, next_covers};
use crate::app::reducer::edits::{
    add_playlist, already_in, change_checked, edit_icon, edited, keep_list, remove_found,
};
use crate::app::reducer::lists::{
    edited_during_recheck, liked_elsewhere, liked_now, next_update, read_liked, rechecked, rechecked_list,
    tracks_loaded, updated_page,
};
use crate::app::reducer::search::{clear_search_results, due_search, search_edit, search_terms};
use crate::app::session::{restore, row_back, waiting_list, Session};
use crate::app::settings::Row;
use crate::app::state::{Typing, WebLogin};
use crate::app::store::{step, Listing, Paged, Search};
use crate::app::{model, Action, AppState, Effect};
use std::time::{Duration, Instant};

pub(in crate::app) mod background;
pub(in crate::app) mod commands;
pub(in crate::app) mod covers;
pub(in crate::app) mod edits;
pub(in crate::app) mod lists;
pub(in crate::app) mod search;

pub(in crate::app) const LOAD_MARGIN: usize = 10;

/// Releases come 10 per call, so page in closer to the end.
pub(in crate::app) const RELEASE_MARGIN: usize = 3;

/// Rest before the next page is asked for (`page_due`).
pub(in crate::app) const PAGE_IDLE: Duration = Duration::from_millis(300);

/// Search pages are only 10 long, so page in a little before the end.
pub(in crate::app) const SEARCH_MARGIN: usize = 3;

/// Spotify refuses a longer query.
pub(in crate::app) const QUERY_MAX: usize = 250;

/// Typing pause after which the query is sent.
pub(in crate::app) const SEARCH_IDLE: Duration = Duration::from_millis(300);

/// Cards, nearest the cursor, whose covers an artist page loads. Under the cap,
/// or they would push each other out and load for ever.
pub(in crate::app) const COVER_WANTED: usize = 500;

pub(in crate::app) const COVER_BATCH: usize = 3;

/// Rest between batches that downloaded something.
pub(in crate::app) const COVER_PAUSE: Duration = Duration::from_millis(250);

pub(in crate::app) const ERROR_TTL: Duration = Duration::from_secs(8);

/// Rows either side of the cursor that background work looks at: about a
/// screenful, never the whole list.
pub(in crate::app) const BACKGROUND_WINDOW: usize = 25;

/// Artist pages kept for instant revisits.
pub(in crate::app) const ARTIST_PAGES_CAP: usize = 16;

/// Tracks that may fail to load in a row before playback stops.
pub(in crate::app) const MAX_FAILED_IN_ROW: u8 = 3;

/// How long quitting waits for a library change on its way.
pub(in crate::app) const QUIT_WAIT: Duration = Duration::from_secs(5);

pub(in crate::app) fn set_error(state: &mut AppState, msg: String) {
    let msg = if msg.trim().is_empty() { "Something went wrong, and Spotify gave no details.".into() } else { msg };
    state.last_error = Some(msg);
    state.notice = None;
    state.error_at = Instant::now();
}

pub(in crate::app) fn set_notice(state: &mut AppState, icon: &'static str, msg: String) {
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
pub(in crate::app) fn once(state: &mut AppState, mut effects: Vec<Effect>) -> Vec<Effect> {
    effects.retain(|e| match e {
        Effect::FetchTracks { context, offset } => state.fetching.insert((context.clone(), *offset)),
        Effect::FetchCover { url } => {
            !state.cover_asks.contains_key(url) && state.cover_asks.insert(url.clone(), false).is_none()
        }
        _ => true,
    });
    effects
}

pub(in crate::app) fn apply_action(state: &mut AppState, action: Action) -> Vec<Effect> {
    use Action::*;
    match action {
        FocusPane(p) => {
            state.nav.focus = p;
            vec![]
        }
        SetLibraryMode(mode) => {
            state.nav.focus = Pane::Library;
            state.nav.lib_mode = mode;
            // Artists and albums load the first time they're shown, and any list
            // again if that failed. One already on its way is never asked twice.
            match mode {
                LibraryMode::Playlists if state.store.playlists.items.is_empty() && !state.store.playlists.loading => {
                    state.store.playlists.loading = true;
                    vec![Effect::FetchPlaylists { offset: 0 }]
                }
                LibraryMode::Artists if state.store.artists.items.is_empty() && !state.store.artists.loading => {
                    state.store.artists.loading = true;
                    vec![Effect::FetchArtists { after: None }]
                }
                LibraryMode::Albums if state.store.albums.items.is_empty() && !state.store.albums.loading => {
                    state.store.albums.loading = true;
                    vec![Effect::FetchAlbums { offset: 0 }]
                }
                _ => vec![],
            }
        }
        CyclePane => {
            state.nav.focus = state.nav.focus.next();
            vec![]
        }
        ResizePane(delta) => {
            // With one pane there's no edge to move.
            if state.nav.focus == Pane::Library && !state.nav.one_pane {
                state.resize_library(delta);
            }
            vec![]
        }
        Layout { library_max, one_pane } => {
            state.nav.lib_max = library_max;
            state.nav.one_pane = one_pane;
            vec![]
        }
        MoveSelection(delta) => move_selection(state, delta),
        MoveAcross(delta) => {
            if state.nav.focus != Pane::Tracks {
                return vec![];
            }
            if let Screen::Settings { selected, .. } = &state.nav.screen {
                return change_setting(state, Row::ALL[*selected], delta);
            }
            let before = cursor(state);
            if let Screen::Artist(page) = &mut state.nav.screen {
                let shown = page.with(state.store.discography(&page.uri));
                let (n, wrap) = (shown.choices().len(), shown.fully_loaded());
                page.selected = step(page.selected, n, delta, wrap);
            }
            rest_then_page(state, before)
        }
        ArtistColumns(n) => {
            state.nav.artist_cols = n.max(1);
            vec![]
        }
        ActivateSelection => activate(state),
        PlaySelection => match (&state.nav.overlay, &state.nav.screen, state.nav.focus) {
            (Overlay::None, Screen::Artist(_), Pane::Tracks) => play_artist_release(state),
            _ => activate(state),
        },

        // No stream to drive: remember the choice for when it's back.
        TogglePlay if state.connection != model::Connection::Online => {
            state.player.resume_on_reconnect = !state.player.resume_on_reconnect;
            vec![]
        }
        TogglePlay if state.player.track.is_none() => vec![],
        TogglePlay if state.player.transport == Transport::Stopped => {
            let (ctx, t) = (state.player.context.clone(), state.player.track.clone());
            t.map(|t| start_track(state, ctx.unwrap_or_default(), t)).unwrap_or_default()
        }
        TogglePlay => {
            if state.player.is_playing() {
                // Freeze the bar at the real position, then stop extrapolating.
                state.player.progress = state.player.display_progress();
                state.player.transport.set_playing(false);
                state.player.last_sync = Instant::now();
                vec![Effect::Pause]
            } else {
                state.player.transport.set_playing(true);
                state.player.last_sync = Instant::now();
                vec![Effect::Resume]
            }
        }
        Next => skip(state, 1),
        Previous => skip(state, -1),
        SeekBy(secs) => {
            let Some(length) = state.player.track.as_ref().map(|t| t.duration) else { return vec![] };
            if state.player.transport.is_empty() {
                return vec![];
            }
            // We own playback state (no poll to correct it), so update locally.
            let to =
                Duration::from_secs(state.player.display_progress().as_secs().saturating_add_signed(secs)).min(length);
            state.player.progress = to;
            state.player.last_sync = Instant::now();
            vec![Effect::Seek { position_ms: to.as_millis() as u32 }]
        }
        VolumeBy(delta) => {
            let v = (state.player.volume as i16 + delta as i16).clamp(0, 100) as u8;
            state.player.volume = v;
            vec![Effect::SetVolume(v)]
        }
        ToggleShuffle => {
            state.player.shuffle = !state.player.shuffle;
            if state.player.shuffle {
                state.player.rebuild_shuffle();
            } else {
                state.player.shuffle_order.clear();
                state.player.shuffle_cursor = 0;
            }
            state.player.upcoming = state.player.next_songs(10);
            vec![]
        }
        CycleRepeat => {
            state.player.repeat = state.player.repeat.cycle();
            state.player.upcoming = state.player.next_songs(10);
            vec![]
        }

        OpenSearch => {
            state.nav.overlay =
                Overlay::Search { query: String::new(), category: model::SearchCategory::Songs, selected: 0 };
            state.store.search = Default::default();
            vec![]
        }
        SearchInput(c) => match &state.nav.overlay {
            Overlay::Search { query, .. } if query.chars().count() >= QUERY_MAX => {
                fail(state, &format!("A search can be {QUERY_MAX} characters at most."))
            }
            _ => search_edit(state, |q| q.push(c)),
        },
        SearchBackspace => search_edit(state, |q| {
            q.pop();
        }),
        Action::SearchCategory(cat) => {
            if let Overlay::Search { category, query, .. } = &mut state.nav.overlay {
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
            if searching(state) && matches!(state.store.search.results, Loadable::Failed) {
                state.last_error = None;
            }
            state.nav.overlay = Overlay::None;
            state.nav.confirm = None;
            vec![]
        }

        OpenCommand => {
            state.nav.overlay = Overlay::Command { input: String::new() };
            state.nav.typing = Typing::default();
            state.nav.confirm = None;
            vec![]
        }
        KeyAfter(waited) => {
            state.nav.typing.key(waited);
            vec![]
        }
        ToggleKeys => {
            state.nav.keys_open = !state.nav.keys_open;
            vec![]
        }
        CommandInput(c) => {
            if let Overlay::Command { input } = &mut state.nav.overlay {
                input.push(c);
                state.nav.confirm = None;
            }
            vec![]
        }
        CommandBackspace => {
            if let Overlay::Command { input } = &mut state.nav.overlay {
                input.pop();
                state.nav.confirm = None;
            }
            vec![]
        }
        SubmitCommand => submit_command(state),

        LoadedPlaylists(p) => {
            state.store.playlists.absorb(p);
            row_back(state, LibraryMode::Playlists);
            waiting_list(state)
        }
        Rechecked(p) => rechecked(state, p),
        RecheckedList(uri, now) => rechecked_list(state, uri, now),
        UpdatedTracks(uri, p) => updated_page(state, uri, p),
        LikedElsewhere(songs) => liked_elsewhere(state, songs),
        LikedNow(now) => liked_now(state, *now),
        LoadedPlaylistLengths { uri, offset, page } => playlist_length_page(state, uri, offset, page),
        LoadedArtists(p) => {
            state.store.artists.absorb(p);
            row_back(state, LibraryMode::Artists);
            // Rows show what's already on disk from earlier visits: no HTTP.
            let uris: Vec<Uri> = state
                .store
                .artists
                .items
                .iter()
                .map(|a| a.uri.clone())
                .filter(|u| state.store.release_totals.get(u).is_none())
                .collect();
            if uris.is_empty() {
                vec![]
            } else {
                vec![Effect::PeekReleases { uris }]
            }
        }
        PeekedReleases(found) => {
            for (uri, total) in found {
                if state.store.release_totals.get(&uri).is_none() {
                    state.store.release_totals.put(&uri, total);
                }
            }
            vec![]
        }
        LoadedAlbums(p) => {
            // Asked for before an edit moved where it starts.
            if state.store.albums.outdated.take_if(|at| *at == p.offset).is_some() {
                return vec![Effect::FetchAlbums { offset: state.store.albums.next_offset() }];
            }
            state.store.albums.absorb(p);
            row_back(state, LibraryMode::Albums);
            vec![]
        }
        LoadedTracks(ctx, p) => {
            state.fetching.remove(&(ctx.clone(), p.offset));
            // An album picked to play (Ctrl+Enter on an artist page) plays once its
            // first page is in; the same page also fills the list if it's on screen.
            let picked = state
                .player
                .pending_album
                .take_if(|(uri, _)| p.offset == 0 && *uri == ctx)
                .map(|(_, back)| (Paged::from(Listing::of(p.items.clone(), p.total)), back));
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
            state.store.covers.put(url, cover);
            vec![]
        }
        LoadedSearch { query: q, cat, offset, page } => {
            if let Overlay::Search { category, query, selected } = &mut state.nav.overlay {
                let Search { results, total, fetched, loading_more } = &mut state.store.search;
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
            let brought = !releases.items.is_empty();
            // The last session's filter and cursor.
            let left = if first && group.is_none() { state.pending.artists.remove(&uri) } else { None };
            if let Some((page, data)) = artist_page_mut(state, &uri) {
                let partial = !data.fully_loaded(page.filter);
                data.add_releases(group, releases);
                if let Some((filter, at)) = left {
                    (page.filter, page.selected) = (filter, at);
                }
                // Sorted now that all of it is here: from the top.
                if page.sort.is_some() && partial && data.fully_loaded(page.filter) {
                    page.selected = 0;
                }
                // The library row's release count comes free with the page.
                if group.is_none() {
                    let total = data.releases.total;
                    state.store.release_totals.put(&uri, total);
                }
            }
            clamp_artist_cursor(state);
            // A filter that waited for this page reads its group now, if it must.
            let unread = |p: &ArtistPage| !p.with(state.store.discography(&p.uri)).shown_read();
            if first && group.is_none() && matches!(&state.nav.screen, Screen::Artist(p) if p.uri == uri && unread(p)) {
                return load_releases(state);
            }
            // A sort reads on to the end, unless a page brought nothing.
            match &mut state.nav.screen {
                Screen::Artist(page) if page.uri == uri && !brought => {
                    let shown = page.with(state.store.discography(&page.uri));
                    if shown.source() == group && !shown.fully_loaded() {
                        page.sort = None;
                    }
                    vec![]
                }
                Screen::Artist(page) if page.uri == uri => read_to_sort(state),
                _ => vec![],
            }
        }
        GoToPlaying => go_to_playing(state),
        Back if matches!(state.nav.screen, Screen::Settings { .. }) => close_settings(state),
        Back => match state.nav.back.pop() {
            Some(uri) if !uri.starts_with("spotify:artist:") => back_to_list(state, uri),
            Some(uri) => {
                let left = state.nav.list().map(str::to_string);
                let fx = open_artist(state, uri, true);
                // On the card just left, which after `g` isn't the last one opened.
                if let (Screen::Artist(page), Some(left)) = (&mut state.nav.screen, left) {
                    page.select(state.store.discography(&page.uri), &left);
                }
                fx
            }
            None => vec![],
        },
        // `n` came first: another song is starting already.
        TrackEnded(uri) if state.player.track.as_ref().is_none_or(|t| t.uri != uri) => vec![],
        TrackEnded(_) => {
            state.player.failed_in_row = 0;
            // The bar stays full while the next page is read.
            state.player.progress = state.player.display_progress();
            state.player.transport.unload();
            advance(state)
        }
        PlayerAt(uri, position) => {
            let current = state.player.track.as_ref().is_some_and(|t| t.uri == uri);
            if current && !state.player.transport.is_empty() {
                state.player.transport.loaded();
                state.stream_failing = false;
                state.player.failed_in_row = 0;
                state.player.progress = position;
                state.player.last_sync = Instant::now();
            }
            vec![]
        }
        PreloadNext => preload_next(state),
        // Starting over meets it as any start does. Not in the middle of a song.
        SavedLoginRefused { client } if state.player.is_playing() => {
            apply_action(state, if client { Action::ClientRefused } else { Action::LoginExpired })
        }
        SavedLoginRefused { .. } => {
            state.start_over = true;
            state.should_quit = true;
            vec![]
        }
        StartFailed(why) => {
            state.start_failed = Some(why);
            quit(state)
        }
        // Only a restart helps then, whatever a reconnect on its way comes to.
        Connection(_) if state.connection == model::Connection::NoSound => vec![],
        Connection(c) => connection_changed(state, c),
        Reconnect if !state.needs_reconnect() => vec![],
        Reconnect => {
            if let Some(left) = state.reconnect_wait() {
                return fail(state, &format!("You can reconnect again in {}s.", left.as_secs() + 1));
            }
            state.reconnected_at = Some(Instant::now());
            let mut fx = vec![];
            if state.stream_needs_reconnect() {
                // At once, so pressing it again can't start another.
                connection_changed(state, model::Connection::Reconnecting);
                fx.push(Effect::Reconnect);
            }
            if state.login_needs_reconnect() {
                state.web_login = WebLogin::InBrowser;
                // What it said about the old login would hide where to go.
                state.last_error = None;
                fx.push(Effect::Login);
            }
            fx
        }
        LoginExpired => {
            if state.web_login == WebLogin::Good {
                state.web_login = WebLogin::Expired;
            }
            vec![]
        }
        Action::ClientRefused => {
            state.web_login = WebLogin::ClientRefused;
            vec![]
        }
        LoggedIn => {
            state.web_login = WebLogin::Good;
            state.last_error = None;
            vec![]
        }
        // The stream is down: failures are expected, and nothing should skip.
        PlaybackFailed(..) if state.connection != model::Connection::Online => vec![],
        // The next song couldn't be made ready, or one skipped since: this one plays on.
        PlaybackFailed(uri, _) if state.player.track.as_ref().is_some_and(|t| t.uri != uri) => vec![],
        // A stream error often passes: once more, where it was, before anything is said.
        PlaybackFailed(uri, _) if !state.player.retried && state.player.track.is_some() => {
            state.player.retried = true;
            state.player.progress = state.player.display_progress();
            reload(state, uri)
        }
        PlaybackFailed(_, msg) => {
            state.player.progress = state.player.display_progress();
            state.player.transport.unload();
            set_error(state, format!("playback failed: {msg}"));
            if state.pending.held && !state.player.is_playing() {
                return vec![];
            }
            // On to the next track instead of stalling, but not through the
            // whole list when nothing can play.
            state.player.failed_in_row += 1;
            if state.player.failed_in_row < MAX_FAILED_IN_ROW {
                return advance(state);
            }
            state.player.failed_in_row = 0;
            state.stream_failing = true;
            set_error(
                state,
                "Several tracks in a row couldn't play. Check your connection, press R for a fresh connection to Spotify, then play a track again.".into(),
            );
            state.player.transport.set_playing(false);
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
            fx.extend(read_liked(state));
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
                state.store.saved.entry(uri.clone()).or_insert(saved);
            }
            change_checked(state, &uri)
        }
        CreatedPlaylist(p) => {
            state.changing = false;
            edited_during_recheck(state);
            // It has no songs yet, so its length needs no call.
            state.store.playlist_lengths.put(&p.uri, Some(Duration::ZERO));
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
            match effect {
                Effect::FetchPlaylists { .. } => waiting_list(state),
                _ => vec![],
            }
        }
        // Unlike a second Ctrl+C, another one from the system doesn't cut the wait short.
        Terminate if state.quitting.is_some() => vec![],
        Quit | Terminate => quit(state),
    }
}

pub fn bootstrap_effects(state: &mut AppState, saved: Session) -> Vec<Effect> {
    state.store.playlists.loading = true;
    // The playlists always: other library lists only if the last session showed one.
    let mut effects = vec![Effect::FetchPlaylists { offset: 0 }];
    effects.extend(restore(state, saved));
    once(state, effects)
}

/// At once, unless a library change is on its way: that would be lost. Asked
/// again, it doesn't wait.
pub(in crate::app) fn quit(state: &mut AppState) -> Vec<Effect> {
    if state.changing && state.quitting.is_none() {
        state.quitting = Some(Instant::now());
        let text = if state.logout {
            "Finishing your last change, then logging out. Press Ctrl+C to log out now."
        } else {
            "Finishing your last change. Press Ctrl+C to quit now."
        };
        set_notice(state, "…", text.into());
    } else {
        state.should_quit = true;
    }
    vec![]
}

pub(in crate::app) fn fail(state: &mut AppState, msg: &str) -> Vec<Effect> {
    set_error(state, msg.into());
    vec![]
}

/// Only what waited for this request stops waiting; the rest is still on its way.
pub(in crate::app) fn request_failed(state: &mut AppState, effect: &Effect) {
    match effect {
        Effect::FetchPlaylists { .. } => state.store.playlists.load_failed(),
        Effect::RecheckPlaylists | Effect::RecheckList { .. } => state.recheck = None,
        // Still marked as changed, so `:refresh` or opening it reads it.
        Effect::UpdateTracks { context, .. } => state.updates.retain(|u| u.uri != *context),
        Effect::FetchArtists { .. } => state.store.artists.load_failed(),
        Effect::FetchAlbums { .. } => state.store.albums.load_failed(),
        Effect::FetchTracks { context, offset } => {
            state.fetching.remove(&(context.clone(), *offset));
            if state.nav.list() == Some(context.as_str()) {
                if let Some(list) = state.songs_mut() {
                    list.load_failed();
                }
                // Read for a sort: don't go on asking.
                if state.songs().has_more() {
                    state.sort_songs_by(None);
                }
                state.nav.set_finding(None);
            } else if let Some(list) = state.store.get_mut(context).filter(|l| l.next_offset() == *offset) {
                list.load_failed();
            }
            if state.player.context.as_ref() == Some(context) {
                state.player.queue.load_failed();
                // The song ended waiting for this page, so nothing plays now.
                if std::mem::take(&mut state.player.pending_advance) && state.player.transport.is_empty() {
                    state.player.transport.set_playing(false);
                }
            }
            state.player.pending_album.take_if(|(uri, _)| uri == context);
        }
        Effect::FetchReleases { uri, group, .. } => {
            if let Some((page, data)) = artist_page_mut(state, uri) {
                data.stop_loading(*group);
                // Read for a sort: don't go on asking.
                if !data.fully_loaded(page.filter) {
                    page.sort = None;
                }
            }
        }
        Effect::Search { query: q, cat, .. } => {
            if let Overlay::Search { category, query, .. } = &state.nav.overlay {
                let Search { results, loading_more, .. } = &mut state.store.search;
                if category == cat && search_terms(query) == *q {
                    *loading_more = false;
                    if matches!(results, Loadable::Loading) {
                        *results = Loadable::Failed;
                    }
                }
            }
        }
        Effect::ReadLiked { .. } => state.liked_reading = None,
        Effect::Edit(Edit::Like(track) | Edit::Unlike(track)) => {
            state.own_likes.remove(&track.uri);
            state.changing = false;
        }
        Effect::Edit(_) | Effect::CreatePlaylist { .. } | Effect::ReadAdded(_) => state.changing = false,
        Effect::Login => state.web_login = WebLogin::Expired,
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
