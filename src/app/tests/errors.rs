//! What a failed request stops, and that it can be asked again.

use super::*;

#[test]
fn a_failure_stops_only_the_list_that_asked() {
    let mut s = state_with(1, 60, 0);
    s.tracks.loading = true;
    s.play_queue.loading = true;
    s.pending_advance = true;
    reduce(&mut s, Action::PortFailed(Effect::FetchCover { url: "c".into() }, "offline".into()));
    assert!(s.tracks.loading && s.play_queue.loading && s.pending_advance, "a cover is no one's page");

    let other = Effect::FetchTracks { context: "spotify:playlist:other".into(), offset: 0 };
    reduce(&mut s, Action::PortFailed(other, "offline".into()));
    assert!(s.tracks.loading && s.pending_advance, "another list's page");

    reduce(&mut s, Action::PortFailed(Effect::FetchTracks { context: CTX.into(), offset: 1 }, "offline".into()));
    assert!(!s.tracks.loading && !s.play_queue.loading && !s.pending_advance);
}

#[test]
fn a_failed_library_list_is_asked_again_once_however_fast_the_keys() {
    for mode in [LibraryMode::Playlists, LibraryMode::Artists, LibraryMode::Albums] {
        let mut s = AppState::new();
        let sent = reduce(&mut s, Action::SetLibraryMode(mode)).remove(0);
        assert!(reduce(&mut s, Action::SetLibraryMode(mode)).is_empty(), "already on its way");
        reduce(&mut s, Action::PortFailed(sent, "offline".into()));
        assert!(s.playlists.failed || s.artists.failed || s.albums.failed, "not taken for an empty list");
        let sent: usize = (0..50).map(|_| reduce(&mut s, Action::SetLibraryMode(mode)).len()).sum();
        assert_eq!(sent, 1, "{mode:?}: 50 presses, one call");
    }
}
