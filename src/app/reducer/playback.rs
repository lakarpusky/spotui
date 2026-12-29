use crate::app::model::{Connection, RepeatMode, Track, Uri};
use crate::app::nav::open::park_view;
use crate::app::nav::{Pane, Screen};
use crate::app::reducer::covers::want_cover;
use crate::app::reducer::lists::{check_saved, drop_cut_sort};
use crate::app::reducer::set_error;
use crate::app::state::Deck;
use crate::app::store::{Cursor, Listing, Paged};
use crate::app::{AppState, Effect};
use std::time::{Duration, Instant};

pub(in crate::app) fn start_track(state: &mut AppState, context: Uri, t: Track) -> Vec<Effect> {
    state.playback.track = Some(t.clone());
    state.pending.held = false;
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
pub(in crate::app) fn connection_changed(state: &mut AppState, c: Connection) -> Vec<Effect> {
    let was_online = state.connection == Connection::Online;
    if was_online && c != Connection::Online {
        // Their pushes may be lost with it.
        state.own_likes.clear();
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
pub(in crate::app) fn reload(state: &mut AppState, track: Uri) -> Vec<Effect> {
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
pub(in crate::app) fn go_to_playing(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.playing_context.clone() else { return vec![] };
    state.nav.focus = Pane::Tracks;
    if matches!(state.nav.screen, Screen::Settings { .. }) {
        park_view(state); // the list behind it may be the one playing
    }
    let playing = state.playback.track.as_ref().map(|t| t.uri.clone());
    let is_playing = |t: &Track| Some(&t.uri) == playing.as_ref();
    let on_screen = matches!(state.nav.screen, Screen::Tracks(_)) && state.nav.list() == Some(ctx.as_str());
    if !on_screen {
        park_view(state);
        // The list held follows edits, the queue doesn't. Read as far as the
        // queue, it's right even without the playing song: that one was removed.
        // A search held may be another one.
        let read = state.play_queue.next_offset();
        let right = |l: &Listing<Track>| l.next_offset() >= read || l.items.iter().any(is_playing);
        if ctx != "spotui:search" && state.store.held(&ctx).is_some_and(right) {
            drop_cut_sort(state, &ctx);
            state.store.show(&ctx);
        } else {
            state.store.put(&ctx, state.play_queue.copy());
            state.nav.cursors.insert(ctx.clone(), Cursor { selected: 0, sort: state.play_queue.sort });
        }
    }
    // Also when on screen: it may have been opened another way since.
    state.nav.back = state.playing_back.clone();
    // The playing song must show, if it's still in the list.
    state.nav.show_list(ctx.clone());
    // The list on screen may have changed since: then the first copy will do.
    let at = state.play_queue.selected;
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

/// Marked in the queue, so it's passed over from now on. Not a failed
/// connection, so it doesn't count towards stopping.
pub(in crate::app) fn song_unavailable(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    let playing = state.playback.track.iter_mut();
    playing.chain(&mut state.play_queue.items).filter(|t| t.uri == uri).for_each(|t| t.playable = false);
    state.queue = upcoming(state, 10);
    let Some(t) = state.playback.track.clone().filter(|t| t.uri == uri) else { return vec![] };
    if state.connection != Connection::Online {
        return vec![];
    }
    set_error(state, unavailable(&t));
    state.deck = Deck::Empty;
    if state.pending.held && !state.playback.is_playing {
        return vec![];
    }
    advance(state)
}

pub(in crate::app) fn unavailable(t: &Track) -> String {
    format!("“{}” isn't available on Spotify, so it can't play.", t.title)
}

/// Play the list on screen from its cursor: it becomes the play queue.
pub(in crate::app) fn play_from_view(state: &mut AppState, context: Uri) -> Vec<Effect> {
    // Only an order on screen is played: not one still waiting for the list.
    let rows = state.rows();
    let list = Paged { list: rows.list.copy(), selected: rows.selected, sort: rows.sorted() };
    let back = state.nav.back.clone();
    play_list(state, context, list, back)
}

/// An album from an artist page, from track 1, with it as the queue. Kept in
/// the store, so playing it again costs nothing.
pub(in crate::app) fn play_album(state: &mut AppState, album: Uri, list: Paged<Track>, back: Vec<Uri>) -> Vec<Effect> {
    // From track 1, whatever order it was last seen in.
    let list = Paged { selected: 0, sort: None, ..list };
    // Its cursor stays if it's the one on screen.
    if state.nav.list() != Some(album.as_str()) {
        state.nav.cursors.remove(&album);
    }
    state.store.put(&album, list.copy());
    play_list(state, album, list, back)
}

/// Play `list` (from `context`) from its cursor, as the play queue; `back` is
/// the Esc trail `g` returns with.
pub(in crate::app) fn play_list(state: &mut AppState, context: Uri, list: Paged<Track>, back: Vec<Uri>) -> Vec<Effect> {
    let at = list.selected;
    if at >= list.items.len() {
        return vec![];
    }
    state.failed_in_row = 0;
    state.pending_album = None;
    state.playing_back = back;
    state.playing_name = state.context_name(&context);
    state.playing_context = Some(context.clone());
    state.play_order = list.sorted().map_or_else(Vec::new, |_| list.matching(""));
    state.play_queue = list;
    if state.playback.shuffle {
        rebuild_shuffle_order(state);
    }
    play_at(state, context, at)
}

pub(in crate::app) fn play_at(state: &mut AppState, context: Uri, at: usize) -> Vec<Effect> {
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
pub(in crate::app) fn upcoming(state: &AppState, n: usize) -> Vec<Track> {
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

/// Shuffle the play queue, the current track first.
pub(in crate::app) fn rebuild_shuffle_order(state: &mut AppState) {
    let len = state.play_queue.items.len();
    let mut order: Vec<usize> = (0..len).collect();
    state.rng.shuffle(&mut order);
    if let Some(idx) = order.iter().position(|&i| i == state.play_queue.selected) {
        order.swap(0, idx);
    }
    state.shuffle_order = order;
    state.shuffle_cursor = 0;
}

/// Tracks from `from` on joined the queue: each goes to a random place among
/// the songs still to come, so what played (Previous) stays as it was.
pub(in crate::app) fn extend_shuffle_order(state: &mut AppState, from: usize) {
    if state.shuffle_order.is_empty() {
        return rebuild_shuffle_order(state);
    }
    for i in from..state.play_queue.items.len() {
        let ahead = state.shuffle_order.len() - state.shuffle_cursor;
        let at = state.shuffle_cursor + 1 + state.rng.usize(..ahead);
        state.shuffle_order.insert(at, i);
    }
}

/// Repeat-all starts the list over after its last song, once all of it is here.
pub(in crate::app) fn goes_round(state: &AppState) -> bool {
    state.playback.repeat == RepeatMode::Context && !state.play_queue.has_more()
}

/// The queue index of the `turn`th song to play: shuffle has its own order.
pub(in crate::app) fn queue_index(state: &AppState, turn: usize) -> Option<usize> {
    if state.playback.shuffle {
        return state.shuffle_order.get(turn).copied();
    }
    if !state.play_order.is_empty() {
        return state.play_order.get(turn).copied();
    }
    (turn < state.play_queue.items.len()).then_some(turn)
}

pub(in crate::app) fn song_at(state: &AppState, turn: usize) -> Option<&Track> {
    state.play_queue.items.get(queue_index(state, turn)?)
}

/// The current song's turn. By place, not by song: a list can hold the same
/// one twice.
pub(in crate::app) fn turn_now(state: &AppState) -> usize {
    if state.playback.shuffle {
        return state.shuffle_cursor;
    }
    let at = state.play_queue.selected;
    state.play_order.iter().position(|&i| i == at).unwrap_or(at)
}

/// The turn of the nearest song that can play, going `step` (1 or -1) at a
/// time. None at either end, or if more has to be read.
pub(in crate::app) fn turn_at(state: &AppState, step: i32) -> Option<usize> {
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
pub(in crate::app) fn preload_next(state: &AppState) -> Vec<Effect> {
    // Repeat-one needs nothing: the player still holds the song.
    if state.playback.repeat == RepeatMode::Track {
        return vec![];
    }
    let track = turn_at(state, 1).and_then(|turn| song_at(state, turn));
    track.map(|t| Effect::Preload { track: t.uri.clone() }).into_iter().collect()
}

pub(in crate::app) fn play_turn(state: &mut AppState, context: Uri, turn: usize) -> Vec<Effect> {
    let Some(at) = queue_index(state, turn) else { return vec![] };
    if state.playback.shuffle {
        state.shuffle_cursor = turn;
    }
    play_at(state, context, at)
}

/// Manual skip (n / p keys). Previous always goes to the prior track (in shuffle
/// order while shuffling), and does nothing on the first one. May request more
/// tracks when crossing a page boundary.
pub(in crate::app) fn skip(state: &mut AppState, delta: i32) -> Vec<Effect> {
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
pub(in crate::app) fn advance(state: &mut AppState) -> Vec<Effect> {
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
pub(in crate::app) fn next_in_queue(state: &mut AppState) -> Vec<Effect> {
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
