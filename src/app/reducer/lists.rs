//! Track lists and playlists: pages arriving, `:refresh` and what's kept for later.

use crate::app::model::{Track, Uri};
use crate::app::nav::open::{clamp_artist_cursor, find_song};
use crate::app::nav::LibraryMode;
use crate::app::player::transport::next_in_queue;
use crate::app::ports::{LikedNow, Page};
use crate::app::reducer::commands::to_top;
use crate::app::reducer::edits::onto_shown;
use crate::app::reducer::{fail, set_error, set_notice};
use crate::app::session::song_back;
use crate::app::state::{LikedReading, Update};
use crate::app::store::{Cursor, Listing, Paged};
use crate::app::{model, AppState, Effect};
use std::time::Duration;

/// A page of `ctx`'s tracks: it joins the list on screen and/or the play
/// queue when it continues them.
pub(in crate::app) fn tracks_loaded(state: &mut AppState, ctx: Uri, p: Page<Track>) -> Vec<Effect> {
    let again = read_again(state, &ctx, p.offset);
    if !again.is_empty() {
        return again;
    }
    // A page joins a list only if it continues it, so a stale page
    // (the user switched lists meanwhile) or a repeated one is dropped.
    let continues = state.store.get(&ctx).is_some_and(|list| p.offset == list.next_offset());
    let for_view = continues && state.nav.list() == Some(ctx.as_str());
    let for_queue =
        state.player.context.as_deref() == Some(ctx.as_str()) && p.offset == state.player.queue.next_offset();
    if !for_view && !for_queue {
        no_longer_coming(state, &ctx, p.offset);
        return vec![];
    }
    if for_queue {
        let before = state.player.queue.items.len();
        state.player.queue.absorb(p.clone());
        if state.player.shuffle {
            state.player.extend_shuffle(before);
        }
        state.player.upcoming = state.player.next_songs(10);
    }
    let brought = p.items.len() + p.skipped as usize > 0;
    // The list held takes it too when only the queue asked, so `g` reads on.
    if continues {
        state.store.absorb(&ctx, p);
    } else {
        no_longer_coming(state, &ctx, p.offset);
    }
    if for_view {
        tracks_changed(state, &ctx);
        state.last_error = None;
    }
    let mut fx = if for_view { find_song(state) } else { vec![] };
    // A sort needs the whole list: read on, unless a page brought nothing.
    if for_view && state.track_cursor().sort.is_some() {
        if !state.songs().has_more() {
            to_top(state); // sorted now that all of it is here
        } else if brought {
            fx.extend(request_more_tracks(state));
        } else {
            state.sort_songs_by(None);
        }
    }
    if for_view {
        song_back(state);
    }
    if for_queue && state.player.pending_advance {
        state.player.pending_advance = false;
        fx.extend(next_in_queue(state));
    }
    fx
}

/// The page at `offset` won't join this list.
pub(in crate::app) fn no_longer_coming(state: &mut AppState, ctx: &str, offset: u32) {
    let off_screen = state.nav.list() != Some(ctx);
    let Some(list) = state.store.get_mut(ctx) else { return };
    if list.outdated == Some(offset) || list.next_offset() == offset {
        (list.loading, list.outdated) = (false, None);
        // Never read, so it mustn't pass for an empty list.
        if off_screen && list.items.is_empty() {
            state.store.remove(ctx);
        }
    }
}

/// The songs on screen grew or were replaced: what's derived from them follows.
pub(in crate::app) fn tracks_changed(state: &mut AppState, ctx: &Uri) {
    clamp_artist_cursor(state);
    let songs = state.songs();
    if !songs.has_more() {
        read_whole(state, ctx, songs.items.len(), songs.length());
    }
}

/// A fully loaded playlist gives its exact stats for free.
pub(in crate::app) fn read_whole(state: &mut AppState, uri: &Uri, songs: usize, length: Duration) {
    if let Some(row) = state.store.playlists.items.iter_mut().find(|p| p.uri == *uri) {
        row.track_count = songs as u32;
        state.store.playlist_lengths.put(uri, Some(length));
    }
}

/// Read a changed list again in the background, after any that wait already.
/// The songs here stay up until it's in.
pub(in crate::app) fn start_update(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    match state.updates.iter_mut().find(|u| u.uri == uri) {
        Some(update) => update.restart(),
        None => state.updates.push_back(Update { uri, new: Listing::empty(), quiet: false }),
    }
    set_notice(state, "↻", "There are new changes. Updating in the background.".into());
    next_update(state)
}

pub(in crate::app) fn updating(state: &AppState, uri: &str) -> bool {
    state.updates.iter().any(|u| u.uri == uri)
}

/// The next page of the first list being updated: one call at a time, none
/// while a library change is on its way.
pub(in crate::app) fn next_update(state: &mut AppState) -> Vec<Effect> {
    let Some(Update { uri, new, .. }) = state.updates.front_mut().filter(|u| !u.new.loading && !state.changing) else {
        return vec![];
    };
    new.loading = true;
    vec![Effect::UpdateTracks { context: uri.clone(), offset: new.next_offset() }]
}

/// A page read again. The new list takes over once it holds as many songs as
/// were loaded, the one under the cursor included.
pub(in crate::app) fn updated_page(state: &mut AppState, uri: Uri, p: Page<Track>) -> Vec<Effect> {
    let on_screen = state.nav.list() == Some(uri.as_str());
    let old = if on_screen { state.store.get(&uri) } else { state.store.held(&uri) }.map(Listing::copy);
    let Some(Update { new, quiet, .. }) = state.updates.front_mut().filter(|u| u.uri == uri && u.new.loading) else {
        return vec![];
    };
    let quiet = *quiet;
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
    let cursor = state.nav.cursors.get(&uri).copied().unwrap_or_default();
    let row = cursor.selected;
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
    let mut list = Paged { list: std::mem::take(new), selected, sort: cursor.sort };
    state.updates.pop_front();
    if on_screen {
        // A page the cursor asked for may be on its way: it counts if it still fits.
        let shown = state.songs();
        if shown.loading && shown.next_offset() == list.next_offset() {
            (list.loading, list.outdated) = (true, shown.outdated);
        }
        onto_shown(&mut list, state.nav.list_filter());
    } else {
        onto_shown(&mut list, "");
    }
    if !on_screen && list.items.is_empty() {
        state.store.remove(&uri);
    } else {
        state.nav.cursors.insert(uri.clone(), Cursor { selected: list.selected, sort: list.sort });
        state.store.put(&uri, list.list);
        if on_screen {
            tracks_changed(state, &uri);
        } else if let Some(list) = state.store.get(&uri).filter(|l| !l.has_more()) {
            read_whole(state, &uri, list.items.len(), list.length());
        }
    }
    if same && !quiet {
        recheck_done(state, false);
    }
    next_update(state)
}

/// Spotify pushed that these songs were liked or unliked.
pub(in crate::app) fn liked_elsewhere(state: &mut AppState, mut songs: Vec<Uri>) -> Vec<Effect> {
    songs.retain(|s| !state.own_likes.remove(s));
    // Which way each went isn't said.
    for song in &songs {
        state.store.saved.remove(song);
    }
    state.liked_pushed.extend(songs);
    read_liked(state)
}

/// One read for all that's waiting: one at a time, and none while a library
/// change is on its way.
pub(in crate::app) fn read_liked(state: &mut AppState) -> Vec<Effect> {
    if state.liked_pushed.is_empty() || state.liked_reading.is_some() || state.changing {
        return vec![];
    }
    let songs = std::mem::take(&mut state.liked_pushed);
    state.liked_reading = Some(LikedReading { songs: songs.clone(), crossed: false });
    vec![Effect::ReadLiked { songs }]
}

/// The top of Liked Songs after a push: its row follows, and a list that's
/// held takes the page as an update does, reading on only as far as it must.
pub(in crate::app) fn liked_now(state: &mut AppState, now: LikedNow) -> Vec<Effect> {
    let Some(reading) = state.liked_reading.take() else { return vec![] };
    if reading.crossed || state.changing {
        state.liked_pushed.extend(reading.songs);
        return read_liked(state);
    }
    let uri: Uri = model::LIKED_URI.into();
    update_playlist(state, now.row);
    match now.length {
        Some(length) => state.store.playlist_lengths.put(&uri, Some(length)),
        // The one known is old: the background lane reads it again.
        None if state.store.playlist_lengths.get(&uri).is_some_and(Option::is_some) => {
            state.store.playlist_lengths.remove(&uri)
        }
        None => {}
    }
    let mut fx = vec![];
    if state.store.held(&uri).is_some() {
        state.store.outdate(&uri);
        let idle = state.updates.is_empty();
        match state.updates.iter_mut().find(|u| u.uri == uri) {
            Some(update) => update.restart(),
            None => {
                let new = Listing { loading: idle, ..Listing::empty() };
                state.updates.push_back(Update { uri: uri.clone(), new, quiet: true });
            }
        }
        fx = if idle { updated_page(state, uri, now.page) } else { next_update(state) };
    }
    fx.extend(read_liked(state));
    fx
}

/// Where the rest of Liked Songs starts in the `old` list, once that's known to
/// be right. New songs only go on top, so with as many left after the last one
/// read as there were, they're the same ones: no need to read them.
pub(in crate::app) fn known_rest(old: &Listing<Track>, new: &Listing<Track>) -> Option<usize> {
    if old.skipped != 0 || new.skipped != 0 {
        return None; // where the songs left out were isn't known
    }
    let last = new.items.last()?;
    let at = old.items.iter().position(|t| t.uri == last.uri)? + 1;
    (old.total.checked_sub(at as u32) == new.total.checked_sub(new.items.len() as u32)).then_some(at)
}

/// The page at `offset` was on its way when its list was edited: ask for it
/// where it starts now. One call when both lists wait for the same page.
pub(in crate::app) fn read_again(state: &mut AppState, ctx: &Uri, offset: u32) -> Vec<Effect> {
    let mut starts = Vec::new();
    let on_screen = state.nav.list() == Some(ctx.as_str());
    if let Some(list) = state.store.get_mut(ctx).filter(|_| on_screen) {
        if list.outdated.take_if(|at| *at == offset).is_some() {
            starts.push(list.next_offset());
        }
    }
    let queued = state.player.context.as_ref() == Some(ctx);
    if queued && state.player.queue.outdated.take_if(|at| *at == offset).is_some() {
        starts.push(state.player.queue.next_offset());
        if !on_screen {
            no_longer_coming(state, ctx, offset);
        }
    }
    starts.dedup();
    starts.into_iter().map(|offset| Effect::FetchTracks { context: ctx.clone(), offset }).collect()
}

pub(in crate::app) fn edited_during_recheck(state: &mut AppState) {
    if let Some(asked) = &mut state.recheck {
        asked.edited = true;
    }
    if let Some(reading) = &mut state.liked_reading {
        reading.crossed = true;
    }
}

/// False when an edit made here crossed the answer to `:refresh`: it may be from
/// before that, and would undo it here.
pub(in crate::app) fn recheck_holds(state: &mut AppState) -> bool {
    let holds = state.recheck.take().is_some_and(|asked| !asked.edited) && !state.changing;
    if !holds {
        state.refreshed_at = None;
        set_error(state, "Your library changed meanwhile. Type :refresh again.".into());
    }
    holds
}

pub(in crate::app) fn rechecked(state: &mut AppState, page: Page<model::Playlist>) -> Vec<Effect> {
    if !recheck_holds(state) {
        return vec![];
    }
    let changed = update_playlists(state, page);
    recheck_done(state, changed);
    vec![]
}

pub(in crate::app) fn recheck_done(state: &mut AppState, changed: bool) {
    set_notice(state, "↻", if changed { "Updated" } else { "Nothing changed" }.into());
}

/// The list `:refresh` asked about: its songs are read again if they changed.
pub(in crate::app) fn rechecked_list(state: &mut AppState, uri: Uri, now: Option<model::Playlist>) -> Vec<Effect> {
    if !recheck_holds(state) {
        return vec![];
    }
    let Some(now) = now else { return fail(state, "This playlist isn't in your library any more.") };
    let on_screen = state.nav.list() == Some(uri.as_str());
    let now = update_playlist(state, now);
    // Also when it changed before and couldn't be read then.
    if !state.store.is_outdated(&uri) && !(on_screen && state.songs().items.is_empty() && now.track_count > 0) {
        recheck_done(state, false);
        return vec![];
    }
    start_update(state, uri)
}

/// Its row follows, as returned; if its songs changed, they're read again when opened.
pub(in crate::app) fn update_playlist(state: &mut AppState, mut new: model::Playlist) -> model::Playlist {
    /// Beyond this a new length costs too many calls for the few minutes it's off.
    const LENGTH_AGAIN_MAX: u32 = 100;
    let Some(row) = state.store.playlists.items.iter_mut().find(|p| p.uri == new.uri) else {
        state.store.outdate(&new.uri); // nothing to compare it with
        return new;
    };
    let same = new.version.is_some() && row.version == new.version;
    if same {
        // An opened list counted only the songs that are available.
        new.track_count = row.track_count;
    }
    let old = std::mem::replace(row, new.clone());
    if !same {
        state.store.outdate(&new.uri);
        // It changed again: what was read of it is old too.
        state.updates.iter_mut().filter(|u| u.uri == new.uri).for_each(Update::restart);
        // An edit made here moved the count and the length already.
        if old.track_count != new.track_count && new.track_count <= LENGTH_AGAIN_MAX {
            state.store.playlist_lengths.remove(&new.uri);
        }
    }
    new
}

/// The playlists as they are now, the cursor kept on its row. True if any changed.
pub(in crate::app) fn update_playlists(state: &mut AppState, page: Page<model::Playlist>) -> bool {
    let old = state.store.playlists.items.clone();
    let items: Vec<_> = page.items.into_iter().map(|new| update_playlist(state, new)).collect();
    let row = state.nav.lib_cursors[0].selected;
    let at = items.iter().position(|p| old.get(row).is_some_and(|on| on.uri == p.uri));
    let changed = items != old;
    state.store.playlists = Listing::empty();
    state.nav.lib_cursors[LibraryMode::Playlists.index()] = Cursor { selected: at.unwrap_or(row), sort: None };
    state.store.playlists.absorb(Page { items, ..page });
    let filter = state.nav.lib_filters[LibraryMode::Playlists.index()].clone();
    state.edit_playlists(|l| onto_shown(l, &filter));
    changed
}

/// A sort cut short by leaving is dropped, not taken up again unasked.
pub(in crate::app) fn drop_cut_sort(state: &mut AppState, uri: &str) {
    if state.store.get(uri).is_some_and(Listing::has_more) {
        if let Some(cursor) = state.nav.cursors.get_mut(uri) {
            cursor.sort = None;
        }
    }
}

/// An album or artist opened, when nothing here says whether it's saved or
/// followed: one check.
pub(in crate::app) fn check_saved(state: &mut AppState, uri: &str) -> Option<Effect> {
    if !["spotify:album:", "spotify:artist:", "spotify:track:"].iter().any(|kind| uri.starts_with(kind)) {
        return None;
    }
    (state.library_says(uri).is_none() && state.checking.insert(uri.to_string()))
        .then(|| Effect::CheckSaved { uri: uri.to_string() })
}

pub(in crate::app) fn request_more_tracks(state: &mut AppState) -> Vec<Effect> {
    let Some(context) = state.nav.list().map(str::to_string) else { return vec![] };
    let Some(list) = state.store.get_mut(&context).filter(|l| l.has_more() && !l.loading) else { return vec![] };
    list.loading = true;
    vec![Effect::FetchTracks { offset: list.next_offset(), context }]
}
