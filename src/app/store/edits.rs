//! The lists in memory following a library change.

use crate::app::action::Edit;
use crate::app::app::set_notice;
use crate::app::model::Track;
use crate::app::nav::open::open_list;
use crate::app::nav::{filter, LibraryMode};
use crate::app::store::pages::edited_during_recheck;
use crate::app::store::{Listing, Paged};
use crate::app::sync::Update;
use crate::app::{model, App, Effect};
use std::time::Duration;

pub(in crate::app) fn edit_icon(edit: &Edit) -> &'static str {
    match edit {
        Edit::Like(_) => "♥",
        Edit::Unlike(_) => "♡",
        Edit::Save(_) | Edit::Add { .. } => "+",
        Edit::Unsave(_) | Edit::Remove(_) | Edit::TakeOut { .. } => "−",
        Edit::Follow(_) => "✓",
        Edit::Unfollow(_) => "✕",
    }
}

pub(in crate::app) fn already_in(track: &Track, playlist: &model::Playlist) -> String {
    format!("“{}” is already in {}", track.title, playlist.name)
}

/// The call went through: the lists in memory follow, no refetch.
pub(in crate::app) fn edited(state: &mut App, edit: Edit) -> Vec<Effect> {
    state.changing = false;
    edited_during_recheck(state);
    let saved = match &edit {
        Edit::Save(_) | Edit::Follow(_) | Edit::Like(_) => Some(true),
        Edit::Unsave(_) | Edit::Unfollow(_) | Edit::Unlike(_) => Some(false),
        _ => None,
    };
    if let Some(saved) = saved {
        state.store.saved.insert(edit.uri().to_string(), saved);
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
            if settled(&state.store.playlists) {
                let filter = state.nav.lib_filters[LibraryMode::Playlists.index()].clone();
                state.edit_playlists(|l| drop_items(l, &filter, |i| i.uri == p.uri));
            }
            // It was on screen: back to the list the app starts on.
            if state.nav.list() == Some(p.uri.as_str()) {
                state.nav.back.clear();
                fx = open_list(state, model::LIKED_URI.into());
            }
            // Esc can't lead back to it.
            state.nav.back.retain(|u| *u != p.uri);
            state.player.back.retain(|u| *u != p.uri);
            state.store.remove(&p.uri);
            state.nav.cursors.remove(&p.uri);
            state.sync.updates.retain(|u| u.uri != p.uri);
            state.store.playlist_lengths.remove(&p.uri);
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
            if takes_new(&state.store.albums, state.nav.lib_mode == LibraryMode::Albums) {
                state.store.albums.about_to_change();
                state.edit_albums(|l| add_top(l, a));
            }
            format!("Saved “{name}” to your library")
        }
        Edit::Unsave(a) => {
            if !state.store.albums.items.is_empty() {
                state.store.albums.about_to_change();
                let filter = state.nav.lib_filters[LibraryMode::Albums.index()].clone();
                state.edit_albums(|l| drop_items(l, &filter, |i| i.uri == a.uri));
            }
            format!("Removed “{}” from your library", a.name)
        }
        Edit::Follow(a) => {
            let name = a.name.clone();
            // Followed artists page by the last one's id, so no page on its way moves.
            if takes_new(&state.store.artists, state.nav.lib_mode == LibraryMode::Artists) {
                state.edit_artists(|l| add_top(l, a));
            }
            format!("Following {name}")
        }
        Edit::Unfollow(a) => {
            if !state.store.artists.items.is_empty() {
                let filter = state.nav.lib_filters[LibraryMode::Artists.index()].clone();
                state.edit_artists(|l| drop_items(l, &filter, |i| i.uri == a.uri));
            }
            format!("Unfollowed {}", a.name)
        }
    };
    set_notice(state, icon, msg);
    fx
}

/// The queue keeps playing the songs it has, but a song added to or taken from
/// its list on Spotify moves where its next page starts.
pub(in crate::app) fn shift_queue(state: &mut App, edit: &Edit) {
    let (list, gone) = match edit {
        Edit::Like(_) => (model::LIKED_URI, None),
        Edit::Unlike(t) => (model::LIKED_URI, Some(&t.uri)),
        Edit::TakeOut { playlist, track } => (playlist.uri.as_str(), Some(&track.uri)),
        _ => return,
    };
    if state.player.context.as_deref() != Some(list) {
        return;
    }
    state.player.queue.about_to_change();
    let by = match gone {
        None => 1, // on top
        Some(uri) => {
            // The list as edited here has Spotify's order; the queue may be older.
            let now = if state.nav.list() == Some(list) {
                &state.songs().items
            } else {
                state.store.held(list).map_or(&state.player.queue.items, |l| &l.items)
            };
            let read = state.player.queue.next_offset() as usize;
            -(now.iter().take(read).filter(|t| t.uri == *uri).count() as i32)
        }
    };
    state.player.queue.skipped += by;
}

/// Edit a track list in place. `change` says by how many songs the list grew;
/// `unseen` stands in when none was edited, and a list off screen that didn't
/// hold the song is dropped (the next open reads it again).
pub(in crate::app) fn edit_list(
    state: &mut App,
    uri: &str,
    song: Duration,
    unseen: i32,
    change: impl Fn(&mut Paged<Track>, &str) -> i32,
) {
    let open = state.nav.list() == Some(uri);
    // Off screen too: a page on its way must still be told apart once it lands.
    if let Some(list) = state.store.get_mut(uri) {
        list.about_to_change();
    }
    if let Some(Update { new, .. }) = state.sync.updates.iter_mut().find(|u| u.uri == uri) {
        new.about_to_change();
        if !new.items.is_empty() {
            let mut list = Paged::from(std::mem::take(new));
            change(&mut list, "");
            *new = list.list;
        }
    }
    // Off screen, a list read and found empty follows too.
    let held = state.store.get(uri).is_some_and(|l| !l.items.is_empty() || (!open && !l.loading && !l.failed));
    let filter = if open { state.nav.list_filter().to_string() } else { String::new() };
    let delta = held.then(|| state.edit_rows(uri, |list| change(list, &filter))).flatten();
    let seen = delta.filter(|&d| open || d != 0);
    if !open && seen.is_none() {
        state.store.remove(uri);
    }
    let delta = seen.unwrap_or(unseen);
    if let Some(row) = state.store.playlists.items.iter_mut().find(|p| p.uri == uri) {
        row.track_count = row.track_count.saturating_add_signed(delta);
    }
    // A known length follows, with no call to read it again. Unseen, a removed
    // song may have had copies, so that one is read.
    let known = state.store.playlist_lengths.get(uri).copied().flatten();
    state.store.playlist_lengths.remove(uri);
    if let Some(length) = known.filter(|_| seen.is_some() || delta > 0) {
        let songs = song * delta.unsigned_abs();
        let length = if delta < 0 { length.saturating_sub(songs) } else { length + songs };
        state.store.playlist_lengths.put(uri, Some(length));
    }
}

/// Under Liked Songs, which stays first; the cursor kept on its item.
pub(in crate::app) fn add_playlist(state: &mut App, p: model::Playlist) {
    if !settled(&state.store.playlists) {
        return;
    }
    state.edit_playlists(|list| {
        let at = usize::from(list.items[0].uri == model::LIKED_URI);
        if list.selected >= at {
            list.selected += 1;
        }
        list.items.insert(at, p);
        list.total += 1;
    });
}

/// Whether a new row can join a library list: it holds some, or it's the one on
/// screen, read and found empty. Any other empty list is read when switched to.
pub(in crate::app) fn takes_new<T>(list: &Listing<T>, on_screen: bool) -> bool {
    !list.items.is_empty() || (on_screen && !list.loading && !list.failed)
}

/// Loaded and no page on its way: an edit in place can't clash with one
/// arriving at the old offset.
pub(in crate::app) fn settled<T>(list: &Listing<T>) -> bool {
    !list.items.is_empty() && !list.loading
}

/// New at the top, the cursor kept on the item it was on.
pub(in crate::app) fn add_top<T>(list: &mut Paged<T>, item: T) {
    if !list.items.is_empty() {
        list.selected += 1;
    }
    list.items.insert(0, item);
    list.total += 1;
}

/// Partly loaded, the last page brings the item.
pub(in crate::app) fn add_end<T>(list: &mut Paged<T>, item: T) {
    if !list.has_more() {
        list.items.push(item);
    }
    list.total += 1;
}

/// Drop every match and say how many. The cursor stays on its item, else goes
/// to the next one the filter shows, or the last.
pub(in crate::app) fn drop_items<T: filter::Named>(list: &mut Paged<T>, filter: &str, is: impl Fn(&T) -> bool) -> i32 {
    // Sorted, the row shown next isn't the next item: find it before dropping.
    let next_shown = list.sorted().and_then(|_| {
        let hits = list.matching(filter);
        let (before, after) = hits.split_at(hits.iter().position(|&i| i == list.selected)?);
        let kept = |i: &&usize| !is(&list.items[**i]);
        after.iter().find(kept).or_else(|| before.iter().rev().find(kept)).copied()
    });
    let next_shown = next_shown.map(|at| at - list.items.iter().take(at).filter(|i| is(i)).count());
    let above = list.items.iter().take(list.selected).filter(|i| is(i)).count();
    let before = list.items.len();
    list.items.retain(|i| !is(i));
    let dropped = before - list.items.len();
    list.total = list.total.saturating_sub(dropped as u32);
    list.selected -= above;
    list.selected = next_shown.unwrap_or(list.selected);
    onto_shown(list, filter);
    dropped as i32
}

/// The cursor on a row the filter shows: its own, else the next one, else the last.
pub(in crate::app) fn onto_shown<T: filter::Named>(list: &mut Paged<T>, filter: &str) {
    if list.picked(filter).is_some() {
        return;
    }
    let hits = list.matching(filter);
    let next = hits.iter().find(|&&i| i >= list.selected).or(hits.last());
    list.selected = next.copied().unwrap_or(0);
}
