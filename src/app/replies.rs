//! What Spotify answered, applied.

use crate::app::app::{fail, set_error, set_notice};
use crate::app::commands::to_top;
use crate::app::edits::onto_shown;
use crate::app::loading::{load_releases, read_to_sort, request_more_tracks, start_update};
use crate::app::model::LibraryMode;
use crate::app::model::{Album, Artist, Playlist, Release, ReleaseKind, Track, Uri};
use crate::app::nav::{ArtistPage, Screen};
use crate::app::open::{artist_page_mut, clamp_artist_cursor, find_song};
use crate::app::playback::{next_in_queue, play_album};
use crate::app::ports::{LikedNow, Page};
use crate::app::session::{row_back, song_back, waiting_list};
use crate::app::store::{Cursor, Listing, Paged};
use crate::app::sync::{next_update, read_liked, Update};
use crate::app::{model, sync, App, Effect};

pub(in crate::app) fn playlists_loaded(state: &mut App, p: Page<Playlist>) -> Vec<Effect> {
    state.store.playlists.absorb(p);
    row_back(state, LibraryMode::Playlists);
    waiting_list(state)
}

pub(in crate::app) fn artists_loaded(state: &mut App, p: Page<Artist>) -> Vec<Effect> {
    state.store.artists.absorb(p);
    row_back(state, LibraryMode::Artists);
    sync::peek_releases(&state.store)
}

pub(in crate::app) fn albums_loaded(state: &mut App, p: Page<Album>) -> Vec<Effect> {
    // Asked for before an edit moved where it starts.
    if state.store.albums.outdated.take_if(|at| *at == p.offset).is_some() {
        return sync::albums_again(&state.store);
    }
    state.store.albums.absorb(p);
    row_back(state, LibraryMode::Albums);
    vec![]
}

pub(in crate::app) fn releases_peeked(state: &mut App, found: Vec<(Uri, u32)>) -> Vec<Effect> {
    state.store.add_release_totals(found);
    vec![]
}

pub(in crate::app) fn releases_loaded(
    state: &mut App,
    uri: Uri,
    group: Option<ReleaseKind>,
    releases: Page<Release>,
) -> Vec<Effect> {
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

/// A page of a track list asked for.
pub(in crate::app) fn songs_loaded(state: &mut App, ctx: Uri, p: Page<Track>) -> Vec<Effect> {
    state.sync.fetching.remove(&(ctx.clone(), p.offset));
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

/// A page of `ctx`'s tracks: it joins the list on screen and/or the play
/// queue when it continues them.
pub(in crate::app) fn tracks_loaded(state: &mut App, ctx: Uri, p: Page<Track>) -> Vec<Effect> {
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
pub(in crate::app) fn no_longer_coming(state: &mut App, ctx: &str, offset: u32) {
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
pub(in crate::app) fn tracks_changed(state: &mut App, ctx: &Uri) {
    clamp_artist_cursor(state);
    let songs = state.songs();
    if !songs.has_more() {
        state.store.read_whole(ctx, songs.items.len(), songs.length());
    }
}

/// A page read again. The new list takes over once it holds as many songs as
/// were loaded, the one under the cursor included.
pub(in crate::app) fn updated_page(state: &mut App, uri: Uri, p: Page<Track>) -> Vec<Effect> {
    let on_screen = state.nav.list() == Some(uri.as_str());
    let old = if on_screen { state.store.get(&uri) } else { state.store.held(&uri) }.map(Listing::copy);
    let Some(Update { new, quiet, .. }) = state.sync.updates.front_mut().filter(|u| u.uri == uri && u.new.loading)
    else {
        return vec![];
    };
    let quiet = *quiet;
    new.loading = false;
    // The list was edited here meanwhile: this page may be from before or after.
    if new.outdated.take().is_some() || state.changing {
        return next_update(&mut state.sync, state.changing);
    }
    let Some(old) = old else {
        state.sync.updates.pop_front(); // it left the cache, so opening it reads it anyway
        return next_update(&mut state.sync, state.changing);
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
        return next_update(&mut state.sync, state.changing);
    }
    let same = new.items.iter().map(|t| &t.uri).eq(old.items.iter().map(|t| &t.uri));
    let same = same && (known.is_some() || !new.has_more());
    let selected = copies.get(copy).or(copies.last()).copied().unwrap_or(row);
    let mut list = Paged { list: std::mem::take(new), selected, sort: cursor.sort };
    state.sync.updates.pop_front();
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
            state.store.read_whole(&uri, list.items.len(), list.length());
        }
    }
    if same && !quiet {
        recheck_done(state, false);
    }
    next_update(&mut state.sync, state.changing)
}

/// Spotify pushed that these songs were liked or unliked.
pub(in crate::app) fn liked_elsewhere(state: &mut App, mut songs: Vec<Uri>) -> Vec<Effect> {
    songs.retain(|s| !state.own_likes.remove(s));
    // Which way each went isn't said.
    for song in &songs {
        state.store.saved.remove(song);
    }
    state.sync.liked_pushed.extend(songs);
    read_liked(&mut state.sync, state.changing)
}

/// The top of Liked Songs after a push: its row follows, and a list that's
/// held takes the page as an update does, reading on only as far as it must.
pub(in crate::app) fn liked_now(state: &mut App, now: LikedNow) -> Vec<Effect> {
    let Some(reading) = state.sync.liked_reading.take() else { return vec![] };
    if reading.crossed || state.changing {
        state.sync.liked_pushed.extend(reading.songs);
        return read_liked(&mut state.sync, state.changing);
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
        let idle = state.sync.updates.is_empty();
        match state.sync.updates.iter_mut().find(|u| u.uri == uri) {
            Some(update) => update.restart(),
            None => {
                let new = Listing { loading: idle, ..Listing::empty() };
                state.sync.updates.push_back(Update { uri: uri.clone(), new, quiet: true });
            }
        }
        fx = if idle { updated_page(state, uri, now.page) } else { next_update(&mut state.sync, state.changing) };
    }
    fx.extend(read_liked(&mut state.sync, state.changing));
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

pub(in crate::app) fn edited_during_recheck(state: &mut App) {
    if let Some(asked) = &mut state.sync.recheck {
        asked.edited = true;
    }
    if let Some(reading) = &mut state.sync.liked_reading {
        reading.crossed = true;
    }
}

/// False when an edit made here crossed the answer to `:refresh`: it may be from
/// before that, and would undo it here.
pub(in crate::app) fn recheck_holds(state: &mut App) -> bool {
    let holds = state.sync.recheck.take().is_some_and(|asked| !asked.edited) && !state.changing;
    if !holds {
        state.sync.refreshed_at = None;
        set_error(state, "Your library changed meanwhile. Type :refresh again.".into());
    }
    holds
}

pub(in crate::app) fn rechecked(state: &mut App, page: Page<model::Playlist>) -> Vec<Effect> {
    if !recheck_holds(state) {
        return vec![];
    }
    let changed = update_playlists(state, page);
    recheck_done(state, changed);
    vec![]
}

pub(in crate::app) fn recheck_done(state: &mut App, changed: bool) {
    set_notice(state, "↻", if changed { "Updated" } else { "Nothing changed" }.into());
}

/// The list `:refresh` asked about: its songs are read again if they changed.
pub(in crate::app) fn rechecked_list(state: &mut App, uri: Uri, now: Option<model::Playlist>) -> Vec<Effect> {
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
pub(in crate::app) fn update_playlist(state: &mut App, mut new: model::Playlist) -> model::Playlist {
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
        state.sync.updates.iter_mut().filter(|u| u.uri == new.uri).for_each(Update::restart);
        // An edit made here moved the count and the length already.
        if old.track_count != new.track_count && new.track_count <= LENGTH_AGAIN_MAX {
            state.store.playlist_lengths.remove(&new.uri);
        }
    }
    new
}

/// The playlists as they are now, the cursor kept on its row. True if any changed.
pub(in crate::app) fn update_playlists(state: &mut App, page: Page<model::Playlist>) -> bool {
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
pub(in crate::app) fn drop_cut_sort(state: &mut App, uri: &str) {
    if state.store.get(uri).is_some_and(Listing::has_more) {
        if let Some(cursor) = state.nav.cursors.get_mut(uri) {
            cursor.sort = None;
        }
    }
}

/// The page at `offset` was on its way when its list was edited: ask for it
/// where it starts now. One call when both lists wait for the same page.
pub(in crate::app) fn read_again(state: &mut App, ctx: &Uri, offset: u32) -> Vec<Effect> {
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
    starts.into_iter().map(|offset| sync::page_at(ctx.clone(), offset)).collect()
}
