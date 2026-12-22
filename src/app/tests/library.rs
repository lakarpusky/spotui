//! Library lists and track lists: paging, cursor rules, the track cache.

use super::*;

fn paged_tracks(loaded: usize, total: u32) -> AppState {
    let mut s = state_with(loaded, total, 0);
    s.focus = Pane::Tracks;
    s
}

/// Library with playlists A and B (and an album), B's tracks already loaded.
fn library_with(uris: &[&str]) -> AppState {
    let mut s = AppState::new();
    s.playlists.absorb(page(uris.iter().map(|u| playlist(u)).collect(), uris.len() as u32));
    s.focus = Pane::Library;
    s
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
fn tracks_page_in_near_end() {
    let mut s = state_with(50, 120, 0);
    s.focus = Pane::Tracks;
    s.tracks.selected = 39;
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(fetched_tracks_at(&settle(&mut s)), Some(50));
    assert!(s.tracks.loading);
}

#[test]
fn paging_waits_for_the_cursor_to_rest() {
    let mut s = state_with(50, 120, 0);
    s.focus = Pane::Tracks;
    s.tracks.selected = 30;
    for _ in 0..19 {
        assert!(reduce(&mut s, Action::MoveSelection(1)).is_empty(), "no call while moving");
    }
    assert_eq!(s.tracks.selected, 49, "at the end of what's loaded");
    assert_eq!(fetched_tracks_at(&reduce(&mut s, Action::Tick)), None, "not rested yet");
    // Held at the hard stop the cursor doesn't move, so the rest isn't pushed out.
    let due = s.page_due;
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.page_due, due);
    assert_eq!(fetched_tracks_at(&settle(&mut s)), Some(50), "one call once it rests");
    assert_eq!(fetched_tracks_at(&settle(&mut s)), None, "and only one");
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
fn artists_page_in_by_cursor() {
    let mut s = AppState::new();
    let items = (0..50).map(|i| artist(&format!("spotify:artist:a{i}"))).collect();
    s.artists.absorb(page(items, 80));
    s.focus = Pane::Library;
    s.lib_mode = LibraryMode::Artists;
    s.artists.selected = 39;
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(matches!(fx.as_slice(), [Effect::FetchArtists { after: Some(a) }] if a == "spotify:artist:a49"));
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
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(fx.iter().any(|e| matches!(e, Effect::FetchPlaylists { offset: 50 })));
}

#[test]
fn an_opened_album_is_known_from_the_cache() {
    let mut s = AppState::new();
    let uri = "spotify:album:a";
    s.active_context = Some(uri.into());
    s.tracks.absorb(Page { items: vec![track(1), track(2)], offset: 0, total: 2 });
    s.tracks_duration = Duration::from_secs(600);
    assert_eq!(s.opened_list_info(uri), Some((2, Some(Duration::from_secs(600)))), "on screen");
    s.track_cache.put(uri, &s.tracks, s.tracks_duration, true);
    s.active_context = Some("spotify:playlist:p".into());
    assert_eq!(s.opened_list_info(uri), Some((2, Some(Duration::from_secs(600)))), "after leaving it");
    assert_eq!(s.opened_list_info("spotify:album:never"), None);
}
