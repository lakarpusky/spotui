//! Track lists and playlists: pages arriving, `:refresh` and what's kept for later.

use super::*;

/// A page of `ctx`'s tracks: it joins the list on screen and/or the play
/// queue when it continues them.
pub(super) fn tracks_loaded(state: &mut AppState, ctx: Uri, p: Page<Track>) -> Vec<Effect> {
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
    let brought = p.items.len() + p.skipped as usize > 0;
    if for_view {
        state.tracks.absorb(p);
        tracks_changed(state, &ctx, first_page);
        state.last_error = None;
    }
    let mut fx = if for_view { find_song(state) } else { vec![] };
    // A sort needs the whole list: read on, unless a page brought nothing.
    if for_view && state.tracks.sort.is_some() {
        if !state.tracks.has_more() {
            to_top(state); // sorted now that all of it is here
        } else if brought {
            fx.extend(request_more_tracks(state));
        } else {
            state.tracks.sort = None;
        }
    }
    if for_view {
        song_back(state);
    }
    if for_queue && state.pending_advance {
        state.pending_advance = false;
        fx.extend(next_in_queue(state));
    }
    fx
}

/// The songs on screen grew or were replaced: what's derived from them follows.
pub(super) fn tracks_changed(state: &mut AppState, ctx: &Uri, first_page: bool) {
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
pub(super) fn read_whole(state: &mut AppState, uri: &Uri, songs: usize, length: Duration) {
    if let Some(row) = state.playlists.items.iter_mut().find(|p| p.uri == *uri) {
        row.track_count = songs as u32;
        state.playlist_lengths.put(uri, Some(length));
    }
}

/// Read a changed list again in the background, after any that wait already.
/// The songs here stay up until it's in.
pub(super) fn start_update(state: &mut AppState, uri: Uri) -> Vec<Effect> {
    match state.updates.iter_mut().find(|u| u.uri == uri) {
        Some(update) => update.restart(),
        None => state.updates.push_back(Update { uri, new: Paged::default(), quiet: false }),
    }
    set_notice(state, "↻", "There are new changes. Updating in the background.".into());
    next_update(state)
}

pub(super) fn updating(state: &AppState, uri: &str) -> bool {
    state.updates.iter().any(|u| u.uri == uri)
}

/// The next page of the first list being updated: one call at a time, none
/// while a library change is on its way.
pub(super) fn next_update(state: &mut AppState) -> Vec<Effect> {
    let Some(Update { uri, new, .. }) = state.updates.front_mut().filter(|u| !u.new.loading && !state.changing) else {
        return vec![];
    };
    new.loading = true;
    vec![Effect::UpdateTracks { context: uri.clone(), offset: new.next_offset() }]
}

/// A page read again. The new list takes over once it holds as many songs as
/// were loaded, the one under the cursor included.
pub(super) fn updated_page(state: &mut AppState, uri: Uri, p: Page<Track>) -> Vec<Effect> {
    let on_screen = state.active_context.as_ref() == Some(&uri);
    let old = if on_screen {
        Some(state.tracks.songs_at(state.tracks.selected))
    } else {
        state.track_cache.peek(&uri).cloned().map(Paged::from)
    };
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
    let mut list = Paged { selected, sort: old.sort, ..std::mem::take(new) };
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
    if same && !quiet {
        recheck_done(state, false);
    }
    next_update(state)
}

/// Spotify pushed that these songs were liked or unliked.
pub(super) fn liked_elsewhere(state: &mut AppState, mut songs: Vec<Uri>) -> Vec<Effect> {
    songs.retain(|s| !state.own_likes.remove(s));
    // Which way each went isn't said.
    for song in &songs {
        state.saved.remove(song);
    }
    state.liked_pushed.extend(songs);
    read_liked(state)
}

/// One read for all that's waiting: one at a time, and none while a library
/// change is on its way.
pub(super) fn read_liked(state: &mut AppState) -> Vec<Effect> {
    if state.liked_pushed.is_empty() || state.liked_reading.is_some() || state.changing {
        return vec![];
    }
    let songs = std::mem::take(&mut state.liked_pushed);
    state.liked_reading = Some(LikedReading { songs: songs.clone(), crossed: false });
    vec![Effect::ReadLiked { songs }]
}

/// The top of Liked Songs after a push: its row follows, and a list that's
/// held takes the page as an update does, reading on only as far as it must.
pub(super) fn liked_now(state: &mut AppState, now: LikedNow) -> Vec<Effect> {
    let Some(reading) = state.liked_reading.take() else { return vec![] };
    if reading.crossed || state.changing {
        state.liked_pushed.extend(reading.songs);
        return read_liked(state);
    }
    let uri: Uri = model::LIKED_URI.into();
    if state.active_context.as_ref() == Some(&uri) {
        remember(state, false);
    }
    update_playlist(state, now.row);
    match now.length {
        Some(length) => state.playlist_lengths.put(&uri, Some(length)),
        // The one known is old: the background lane reads it again.
        None if state.playlist_lengths.get(&uri).is_some_and(Option::is_some) => state.playlist_lengths.remove(&uri),
        None => {}
    }
    let mut fx = vec![];
    if state.track_cache.peek(&uri).is_some() {
        state.track_cache.outdate(&uri);
        let idle = state.updates.is_empty();
        match state.updates.iter_mut().find(|u| u.uri == uri) {
            Some(update) => update.restart(),
            None => {
                let new = Paged { loading: idle, ..Default::default() };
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
pub(super) fn known_rest(old: &Paged<Track>, new: &Paged<Track>) -> Option<usize> {
    if old.skipped != 0 || new.skipped != 0 {
        return None; // where the songs left out were isn't known
    }
    let last = new.items.last()?;
    let at = old.items.iter().position(|t| t.uri == last.uri)? + 1;
    (old.total.checked_sub(at as u32) == new.total.checked_sub(new.items.len() as u32)).then_some(at)
}

/// The page at `offset` was on its way when its list was edited: ask for it
/// where it starts now. One call when both lists wait for the same page.
pub(super) fn read_again(state: &mut AppState, ctx: &Uri, offset: u32) -> Vec<Effect> {
    let mut starts = Vec::new();
    for (list, of) in [(&mut state.tracks, &state.active_context), (&mut state.play_queue, &state.playing_context)] {
        if of.as_ref() == Some(ctx) && list.outdated.take_if(|at| *at == offset).is_some() {
            starts.push(list.next_offset());
        }
    }
    starts.dedup();
    starts.into_iter().map(|offset| Effect::FetchTracks { context: ctx.clone(), offset }).collect()
}

pub(super) fn edited_during_recheck(state: &mut AppState) {
    if let Some(asked) = &mut state.recheck {
        asked.edited = true;
    }
    if let Some(reading) = &mut state.liked_reading {
        reading.crossed = true;
    }
}

/// False when an edit made here crossed the answer to `:refresh`: it may be from
/// before that, and would undo it here.
pub(super) fn recheck_holds(state: &mut AppState) -> bool {
    let holds = state.recheck.take().is_some_and(|asked| !asked.edited) && !state.changing;
    if !holds {
        state.refreshed_at = None;
        set_error(state, "Your library changed meanwhile. Type :refresh again.".into());
    }
    holds
}

pub(super) fn rechecked(state: &mut AppState, page: Page<model::Playlist>) -> Vec<Effect> {
    if !recheck_holds(state) {
        return vec![];
    }
    remember(state, false);
    let changed = update_playlists(state, page);
    recheck_done(state, changed);
    vec![]
}

pub(super) fn recheck_done(state: &mut AppState, changed: bool) {
    set_notice(state, "↻", if changed { "Updated" } else { "Nothing changed" }.into());
}

/// The list `:refresh` asked about: its songs are read again if they changed.
pub(super) fn rechecked_list(state: &mut AppState, uri: Uri, now: Option<model::Playlist>) -> Vec<Effect> {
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
pub(super) fn update_playlist(state: &mut AppState, mut new: model::Playlist) -> model::Playlist {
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
pub(super) fn update_playlists(state: &mut AppState, page: Page<model::Playlist>) -> bool {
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

pub(super) fn show_cached(state: &mut AppState, hit: CachedTracks) {
    state.tracks_duration = hit.duration;
    state.tracks = hit.into();
    // A sort cut short by leaving is dropped, not taken up again unasked.
    if state.tracks.has_more() {
        state.tracks.sort = None;
    }
}

/// An album or artist opened, when nothing here says whether it's saved or
/// followed: one check.
pub(super) fn check_saved(state: &mut AppState, uri: &str) -> Option<Effect> {
    if !["spotify:album:", "spotify:artist:", "spotify:track:"].iter().any(|kind| uri.starts_with(kind)) {
        return None;
    }
    (state.library_says(uri).is_none() && state.checking.insert(uri.to_string()))
        .then(|| Effect::CheckSaved { uri: uri.to_string() })
}

/// Save the current track list (and its cursor) to the cache. Search results
/// are a throwaway context and aren't kept, except by `:go`.
pub(super) fn remember(state: &mut AppState, fetched_now: bool) {
    let Some(uri) = state.active_context.as_deref() else { return };
    if uri.starts_with("spotui:") && uri != model::LIKED_URI || state.tracks.items.is_empty() {
        return;
    }
    state.track_cache.put(uri, &state.tracks, state.tracks_duration, fetched_now);
}

pub(super) fn request_more_tracks(state: &mut AppState) -> Vec<Effect> {
    if state.tracks.has_more() && !state.tracks.loading {
        if let Some(ctx) = state.active_context.clone() {
            state.tracks.loading = true;
            return vec![Effect::FetchTracks { context: ctx, offset: state.tracks.next_offset() }];
        }
    }
    vec![]
}
