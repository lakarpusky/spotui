//! Starting, stopping and moving through the queue.

use crate::app::model::{Connection, RepeatMode, Track, Uri};
use crate::app::player::Transport;
use crate::app::reducer::covers::want_cover;
use crate::app::reducer::set_error;
use crate::app::store::Paged;
use crate::app::{AppState, Effect};
use std::time::{Duration, Instant};

pub(in crate::app) fn start_track(state: &mut AppState, context: Uri, t: Track) -> Vec<Effect> {
    state.player.track = Some(t.clone());
    state.pending.held = false;
    state.player.retried = false;
    state.cover_asks.retain(|_, failed| !*failed);
    state.player.transport = Transport::Loading { paused: false };
    state.player.progress = Duration::ZERO;
    state.player.last_sync = Instant::now();
    state.player.upcoming = state.player.next_songs(10);
    let mut effects = Vec::new();
    if state.connection == Connection::Online {
        effects.push(Effect::Play { context, track: t.uri.clone(), position_ms: 0, paused: false });
    } else {
        // It plays once the stream is back.
        state.player.transport.set_playing(false);
        state.player.resume_on_reconnect = true;
    }
    if let Some(e) = want_cover(state, t.cover_url.as_deref()) {
        effects.push(e);
    }
    if let Some(e) = want_cover(state, state.player.upcoming.first().and_then(|q| q.cover_url.as_deref())) {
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
        state.player.progress = state.player.display_progress();
        state.player.last_sync = Instant::now();
        state.player.resume_on_reconnect = state.player.is_playing();
        state.player.transport.set_playing(false);
    }
    let back_online = !was_online && c == Connection::Online;
    state.stream_failing = false;
    state.connection = c;
    if !back_online {
        return vec![];
    }
    state.player.failed_in_row = 0;
    let play = std::mem::take(&mut state.player.resume_on_reconnect);
    let Some(t) = state.player.track.clone() else { return vec![] };
    state.player.transport.set_playing(play);
    reload(state, t.uri)
}

/// Load the current song again where it was, playing or paused.
pub(in crate::app) fn reload(state: &mut AppState, track: Uri) -> Vec<Effect> {
    state.player.transport.load();
    state.player.last_sync = Instant::now();
    vec![Effect::Play {
        context: state.player.context.clone().unwrap_or_default(),
        track,
        position_ms: state.player.progress.as_millis() as u32,
        paused: !state.player.is_playing(),
    }]
}

/// Marked in the queue, so it's passed over from now on. Not a failed
/// connection, so it doesn't count towards stopping.
pub(in crate::app) fn song_unavailable(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    let playing = state.player.track.iter_mut();
    playing.chain(&mut state.player.queue.items).filter(|t| t.uri == uri).for_each(|t| t.playable = false);
    state.player.upcoming = state.player.next_songs(10);
    let Some(t) = state.player.track.clone().filter(|t| t.uri == uri) else { return vec![] };
    if state.connection != Connection::Online {
        return vec![];
    }
    set_error(state, unavailable(&t));
    state.player.transport.unload();
    if state.pending.held && !state.player.is_playing() {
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
    state.player.failed_in_row = 0;
    state.player.pending_album = None;
    state.player.back = back;
    state.player.name = state.context_name(&context);
    state.player.context = Some(context.clone());
    state.player.play_order = list.sorted().map_or_else(Vec::new, |_| list.matching(""));
    state.player.queue = list;
    if state.player.shuffle {
        state.player.rebuild_shuffle();
    }
    play_at(state, context, at)
}

pub(in crate::app) fn play_at(state: &mut AppState, context: Uri, at: usize) -> Vec<Effect> {
    let Some(t) = state.player.queue.items.get(at).cloned() else { return vec![] };
    state.player.queue.selected = at;
    // A page still on its way for `n` mustn't move on from here.
    state.player.pending_advance = false;
    start_track(state, context, t)
}

/// What plays next, made ready. Never a page of the list: that waits until
/// it's needed.
pub(in crate::app) fn preload_next(state: &AppState) -> Vec<Effect> {
    // Repeat-one needs nothing: the player still holds the song.
    if state.player.repeat == RepeatMode::Track {
        return vec![];
    }
    let track = state.player.turn_at(1).and_then(|turn| state.player.song_at(turn));
    track.map(|t| Effect::Preload { track: t.uri.clone() }).into_iter().collect()
}

pub(in crate::app) fn play_turn(state: &mut AppState, context: Uri, turn: usize) -> Vec<Effect> {
    let Some(at) = state.player.queue_index(turn) else { return vec![] };
    if state.player.shuffle {
        state.player.shuffle_cursor = turn;
    }
    play_at(state, context, at)
}

/// Manual skip (n / p keys). Previous always goes to the prior track (in shuffle
/// order while shuffling), and does nothing on the first one. May request more
/// tracks when crossing a page boundary.
pub(in crate::app) fn skip(state: &mut AppState, delta: i32) -> Vec<Effect> {
    match (state.player.context.clone(), state.player.turn_at(delta)) {
        (Some(ctx), Some(turn)) => play_turn(state, ctx, turn),
        (Some(ctx), None) if delta > 0 && state.player.queue.has_more() && !state.player.queue.loading => {
            state.player.pending_advance = true;
            state.player.queue.loading = true;
            vec![Effect::FetchTracks { context: ctx, offset: state.player.queue.next_offset() }]
        }
        _ => vec![],
    }
}

/// Fired when the player finishes a track: advance per repeat mode, or stop at
/// the end of the list. Requests the next page when the loaded list is exhausted.
pub(in crate::app) fn advance(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.player.context.clone() else { return vec![] };
    if state.player.repeat == RepeatMode::Track {
        if let Some(t) = state.player.track.clone().filter(|t| t.playable) {
            return start_track(state, ctx, t);
        }
    }
    next_in_queue(state)
}

/// The song after this one, whatever the repeat mode says about this one: the
/// next page first if it isn't here yet.
pub(in crate::app) fn next_in_queue(state: &mut AppState) -> Vec<Effect> {
    let Some(ctx) = state.player.context.clone() else { return vec![] };
    if let Some(turn) = state.player.turn_at(1) {
        return play_turn(state, ctx, turn);
    }
    if state.player.queue.has_more() && !state.player.queue.loading {
        state.player.pending_advance = true;
        state.player.queue.loading = true;
        return vec![Effect::FetchTracks { context: ctx, offset: state.player.queue.next_offset() }];
    }
    state.player.transport.set_playing(false);
    state.player.progress = Duration::ZERO;
    vec![]
}
