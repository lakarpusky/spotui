//! The background lane: playlist lengths near the cursor, one job at a time.

use super::*;

fn lengths(total: u32, fetched: u32, secs: u64) -> Option<LengthPage> {
    Some(LengthPage { total, fetched, length: Duration::from_secs(secs) })
}

#[test]
fn background_starts_on_tick_one_job_at_a_time() {
    let mut s = AppState::new();
    assert!(reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a"), playlist("b")], 2))).is_empty());
    let fx = reduce(&mut s, Action::Tick);
    assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, offset: 0 }] if uri == "a"));
    assert!(fx[0].is_background());
    assert!(reduce(&mut s, Action::Tick).is_empty(), "one job at a time");
}

#[test]
fn playlist_length_pages_through_then_caches() {
    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a"), playlist("b")], 2)));
    reduce(&mut s, Action::Tick);
    let fx =
        reduce(&mut s, Action::LoadedPlaylistLengths { uri: "a".into(), offset: 0, page: lengths(150, 100, 1000) });
    assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, offset: 100 }] if uri == "a"));
    let fx =
        reduce(&mut s, Action::LoadedPlaylistLengths { uri: "a".into(), offset: 100, page: lengths(150, 50, 500) });
    assert_eq!(s.playlists.items[0].track_count, 150);
    assert_eq!(s.playlist_lengths.get("a"), Some(&Some(Duration::from_secs(1500))));
    assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, offset: 0 }] if uri == "b"));

    // With the login refused the lane waits, and caches nothing for what failed.
    let mut out = AppState::new();
    reduce(&mut out, Action::LoadedPlaylists(page(vec![playlist("a")], 1)));
    reduce(&mut out, Action::Tick);
    reduce(&mut out, Action::LoginExpired);
    assert!(reduce(&mut out, Action::LoadedPlaylistLengths { uri: "a".into(), offset: 0, page: None }).is_empty());
    assert!(reduce(&mut out, Action::Tick).is_empty());
    reduce(&mut out, Action::LoggedIn);
    assert!(matches!(reduce(&mut out, Action::Tick).as_slice(), [Effect::FetchPlaylistLengths { .. }]));

    // A failure is cached too, so it isn't retried until it goes stale.
    reduce(&mut s, Action::LoadedPlaylistLengths { uri: "b".into(), offset: 0, page: None });
    assert!(reduce(&mut s, Action::Tick).is_empty());
    s.playlist_lengths.age("b", Duration::from_secs(25 * 3600));
    assert!(
        matches!(reduce(&mut s, Action::Tick).as_slice(), [Effect::FetchPlaylistLengths { uri, .. }] if uri == "b")
    );
}

#[test]
fn very_long_playlists_skip_the_length() {
    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a")], 1)));
    reduce(&mut s, Action::Tick);
    let fx =
        reduce(&mut s, Action::LoadedPlaylistLengths { uri: "a".into(), offset: 0, page: lengths(5000, 100, 1000) });
    assert!(fx.is_empty());
    assert_eq!(s.playlists.items[0].track_count, 5000);
    assert_eq!(s.playlist_lengths.get("a"), Some(&None));
}

#[test]
fn background_works_near_the_cursor_only() {
    let mut s = AppState::new();
    let items = (0..100).map(|i| playlist(&format!("p{i}"))).collect();
    s.playlists.absorb(page(items, 100));
    s.playlists.selected = 60;
    assert!(
        matches!(reduce(&mut s, Action::Tick).as_slice(), [Effect::FetchPlaylistLengths { uri, .. }] if uri == "p60")
    );
    // With the rows around the cursor cached, the rest of the list is left alone.
    for i in 35..=85 {
        s.playlist_lengths.put(&format!("p{i}"), None);
    }
    s.background = None;
    assert!(reduce(&mut s, Action::Tick).is_empty());
}

#[test]
fn background_only_works_on_the_list_on_screen() {
    let mut s = AppState::new();
    s.lib_mode = LibraryMode::Artists;
    reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a")], 1)));
    assert!(reduce(&mut s, Action::Tick).is_empty());
}

#[test]
fn a_length_that_crashes_is_skipped_quietly_and_the_lane_goes_on() {
    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist("a"), playlist("b")], 2)));
    let sent = reduce(&mut s, Action::Tick).remove(0);
    let fx = reduce(&mut s, Action::PortFailed(sent, "crashed".into()));
    assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, offset: 0 }] if uri == "b"), "{fx:?}");
    assert_eq!(s.last_error, None);
}
