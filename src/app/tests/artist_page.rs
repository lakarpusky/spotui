//! The artist page: one release call per open, the card grid, Enter/Ctrl+Enter/Esc.

use super::*;

fn release(id: &str, kind: model::ReleaseKind) -> model::Release {
    model::Release { uri: format!("spotify:album:{id}"), name: id.into(), kind, year: Some(2020), track_count: 10, cover_url: None }
}

fn api_calls(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter().filter(|e| !matches!(e, Effect::FetchCover { .. })).collect()
}

/// Open the library's artist ARTIST (named "X").
fn open_from_library(s: &mut AppState) -> Vec<Effect> {
    if s.artists.items.is_empty() {
        s.artists.absorb(page(vec![artist(ARTIST)], 1));
    }
    s.lib_mode = LibraryMode::Artists;
    s.focus = Pane::Library;
    reduce(s, Action::ActivateSelection)
}

/// Leave the artist page for a playlist.
fn open_a_playlist(s: &mut AppState) {
    if s.playlists.items.is_empty() {
        s.playlists.absorb(page(vec![playlist("spotify:playlist:p")], 1));
    }
    s.lib_mode = LibraryMode::Playlists;
    s.focus = Pane::Library;
    reduce(s, Action::ActivateSelection);
}

/// An artist page opened from the library, with `releases` of `total` loaded.
fn on_artist_page(releases: Vec<model::Release>, total: u32) -> AppState {
    let mut s = AppState::new();
    open_from_library(&mut s);
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), page(releases, total)));
    s
}

fn artist_page(s: &AppState) -> &ArtistPage {
    match &s.view {
        View::Artist(p) => p,
        View::Tracks => panic!("not on an artist page"),
    }
}

#[test]
fn opening_an_artist_costs_one_release_call_and_no_profile_call() {
    let mut s = AppState::new();
    let fx = open_from_library(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 0, .. }]), "{fx:?}");
    assert_eq!(artist_page(&s).name, "X", "name from the library row");
    assert!(open_from_library(&mut s).is_empty(), "still loading: no second call");
}

#[test]
fn an_artist_from_search_takes_its_name_from_the_result() {
    let mut s = AppState::new();
    s.overlay = Overlay::Search {
        category: model::SearchCategory::Artists,
        query: "x".into(),
        results: Loadable::Loaded(model::SearchResults::Artists(vec![artist(ARTIST)])),
        selected: 0,
        total: 1,
        fetched: 1,
        loading_more: false,
    };
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(s.overlay, Overlay::None));
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { .. }]), "{fx:?}");
    assert_eq!(artist_page(&s).name, "X");
}

#[test]
fn a_revisited_artist_costs_nothing_until_its_releases_are_a_day_old() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    open_a_playlist(&mut s);
    assert!(api_calls(&open_from_library(&mut s)).is_empty());

    open_a_playlist(&mut s);
    s.artist_pages.get_mut(ARTIST).unwrap().age(Duration::from_secs(25 * 60 * 60));
    let fx = open_from_library(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 0, .. }]), "{fx:?}");
    assert_eq!(artist_page(&s).releases.items.len(), 1, "shown while refreshing");
}

#[test]
fn artist_sections_go_albums_singles_compilations() {
    use model::ReleaseKind::*;
    let s = on_artist_page(
        vec![release("c1", Compilation), release("a1", Album), release("s1", Single), release("a2", Album)],
        4,
    );
    let p = artist_page(&s);
    assert_eq!(p.sections(), [(Album, vec![1, 3]), (Single, vec![2]), (Compilation, vec![0])]);
    assert_eq!(p.choices(), [1, 3, 2, 0]);
}

#[test]
fn the_artist_grid_moves_by_rows_keeping_the_column_across_sections() {
    use model::ReleaseKind::*;
    // Albums a0..a4 in rows [a0 a1 a2] [a3 a4]; singles [s0 s1].
    let mut items: Vec<_> = (0..5).map(|i| release(&format!("a{i}"), Album)).collect();
    items.extend((0..2).map(|i| release(&format!("s{i}"), Single)));
    let mut s = on_artist_page(items, 7);
    reduce(&mut s, Action::ArtistColumns(3));
    let at = |s: &AppState| artist_page(s).selected;

    reduce(&mut s, Action::MoveAcross(2));
    assert_eq!(at(&s), 2, "a2");
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(at(&s), 4, "a short row takes its last card: a4");
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(at(&s), 6, "into singles, same column clamped: s1");
    reduce(&mut s, Action::MoveSelection(-1));
    assert_eq!(at(&s), 4, "back to the albums' last row: a4");
    reduce(&mut s, Action::MoveSelection(-1));
    assert_eq!(at(&s), 1, "a1");
    reduce(&mut s, Action::MoveSelection(-1));
    assert_eq!(at(&s), 6, "fully loaded: wraps to the bottom section");
}

#[test]
fn more_releases_load_from_the_grids_last_row() {
    let first = (0..10).map(|i| release(&format!("a{i}"), model::ReleaseKind::Album)).collect();
    let mut s = on_artist_page(first, 25);
    reduce(&mut s, Action::ArtistColumns(4));
    // Rows [0..4] [4..8] [8 9]: the second row is still clear of the end.
    assert!(api_calls(&reduce(&mut s, Action::MoveSelection(1))).is_empty());
    let fx = reduce(&mut s, Action::MoveSelection(1));
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 10, .. }]), "{fx:?}");
}

#[test]
fn releases_page_in_ten_at_a_time_three_from_the_end() {
    let first = (0..10).map(|i| release(&format!("a{i}"), model::ReleaseKind::Album)).collect();
    let mut s = on_artist_page(first, 25);
    let fx = reduce(&mut s, Action::MoveSelection(6));
    assert!(api_calls(&fx).is_empty(), "four from the end: {fx:?}");
    let fx = reduce(&mut s, Action::MoveSelection(1));
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 10, .. }]), "{fx:?}");
    assert!(reduce(&mut s, Action::MoveSelection(1)).is_empty(), "one page at a time");
}

#[test]
fn enter_on_an_album_opens_it_and_esc_returns_to_the_artist() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a0", model::ReleaseKind::Album), release("a1", model::ReleaseKind::Album)], 2);
    reduce(&mut s, Action::MoveSelection(1));
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(s.view, View::Tracks));
    assert_eq!(s.active_context.as_deref(), Some(a1));
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }] if context == a1), "{fx:?}");
    assert!(s.playing_context.is_none(), "opening doesn't play");

    // Esc: the page from memory, cursor where it was, no call.
    let fx = reduce(&mut s, Action::Back);
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(artist_page(&s).selected, 1);
    assert!(reduce(&mut s, Action::Back).is_empty(), "nothing further back");
}

#[test]
fn ctrl_enter_on_an_album_plays_it_from_track_1_in_place() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    let fx = reduce(&mut s, Action::PlaySelection);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }] if context == a1), "{fx:?}");
    assert!(reduce(&mut s, Action::PlaySelection).is_empty(), "already on its way");

    let fx = reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    assert_eq!(played(&fx), Some("spotify:track:1"));
    assert_eq!(s.playing_context.as_deref(), Some(a1));
    assert_eq!(s.play_queue.items.len(), 3);
    assert_eq!(s.playing_name.as_deref(), Some("a1"));
    assert!(matches!(s.view, View::Artist(_)), "stays on the artist page");

    // Again: from the track cache, no call.
    let fx = reduce(&mut s, Action::PlaySelection);
    assert!(!fx.iter().any(|e| matches!(e, Effect::FetchTracks { .. })), "{fx:?}");
    assert_eq!(played(&fx), Some("spotify:track:1"));
}

#[test]
fn opening_an_album_on_its_way_to_play_sends_no_second_call() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::PlaySelection);
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(!fx.iter().any(|e| matches!(e, Effect::FetchTracks { .. })), "{fx:?}");
    let fx = reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    assert_eq!(played(&fx), Some("spotify:track:1"));
    assert_eq!(s.tracks.items.len(), 3, "the same reply fills the open album");
}

#[test]
fn enter_on_a_one_track_release_plays_it_in_place() {
    let one = model::Release { track_count: 1, ..release("s1", model::ReleaseKind::Single) };
    let mut s = on_artist_page(vec![one], 1);
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }] if context == "spotify:album:s1"), "{fx:?}");
    assert!(matches!(s.view, View::Artist(_)), "stays on the artist page");
    assert!(s.back.is_empty());
    assert_eq!(played(&reduce(&mut s, Action::LoadedTracks("spotify:album:s1".into(), page(vec![track(1)], 1)))), Some("spotify:track:1"));
}

#[test]
fn a_newer_pick_replaces_the_album_still_loading() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album), release("a2", model::ReleaseKind::Album)], 2);
    reduce(&mut s, Action::PlaySelection);
    reduce(&mut s, Action::MoveSelection(1));
    reduce(&mut s, Action::PlaySelection);
    let late = reduce(&mut s, Action::LoadedTracks("spotify:album:a1".into(), page(vec![track(1)], 1)));
    assert_eq!(played(&late), None, "the older pick doesn't play");
    let fx = reduce(&mut s, Action::LoadedTracks("spotify:album:a2".into(), page(vec![track(5)], 1)));
    assert_eq!(played(&fx), Some("spotify:track:5"));
}

#[test]
fn a_failed_album_load_plays_nothing_later() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::PlaySelection);
    reduce(&mut s, Action::PortFailed("Spotify has paused loading albums".into()));
    assert_eq!(played(&reduce(&mut s, Action::LoadedTracks(a1.into(), page(vec![track(1)], 1)))), None);
}

#[test]
fn the_release_count_fills_the_artist_row() {
    let s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 21);
    assert_eq!(s.release_totals.get(ARTIST), Some(&21));
}

#[test]
fn artist_rows_fill_from_disk_without_calls_and_keep_fresher_info() {
    let mut s = AppState::new();
    s.release_totals.put("spotify:artist:known", 3);
    let fx = reduce(
        &mut s,
        Action::LoadedArtists(page(vec![artist("spotify:artist:known"), artist("spotify:artist:new")], 2)),
    );
    // Only a disk peek, and only for rows without info.
    assert!(matches!(&fx[..], [Effect::PeekReleases { uris }] if uris == &["spotify:artist:new".to_string()]), "{fx:?}");
    reduce(&mut s, Action::PeekedReleases(vec![("spotify:artist:new".into(), 1), ("spotify:artist:known".into(), 9)]));
    assert_eq!(s.release_totals.get("spotify:artist:new"), Some(&1));
    assert_eq!(s.release_totals.get("spotify:artist:known"), Some(&3), "not overwritten");
}
