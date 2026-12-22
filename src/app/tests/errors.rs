//! Error toasts: readable text and expiry.

use super::*;

#[test]
fn blank_error_gets_readable_text() {
    let mut s = AppState::new();
    reduce(&mut s, Action::PortFailed(Effect::Pause, "  ".into()));
    assert!(s.last_error.as_deref().is_some_and(|m| !m.trim().is_empty()));
}

#[test]
fn errors_expire_on_tick() {
    let mut s = AppState::new();
    reduce(&mut s, Action::PortFailed(Effect::Pause, "boom".into()));
    reduce(&mut s, Action::Tick);
    assert!(s.last_error.is_some());
    s.error_at = Instant::now() - ERROR_TTL;
    reduce(&mut s, Action::Tick);
    assert!(s.last_error.is_none());
}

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
fn failed_artists_and_albums_can_be_opened_again() {
    for mode in [LibraryMode::Artists, LibraryMode::Albums] {
        let mut s = AppState::new();
        let sent = reduce(&mut s, Action::SetLibraryMode(mode)).remove(0);
        assert!(reduce(&mut s, Action::SetLibraryMode(mode)).is_empty(), "already on its way");
        reduce(&mut s, Action::PortFailed(sent, "offline".into()));
        assert!(!s.artists.loading && !s.albums.loading);
        assert_eq!(reduce(&mut s, Action::SetLibraryMode(mode)).len(), 1);
    }
}
