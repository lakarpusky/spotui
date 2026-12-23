//! What a failed request stops, and how it can be asked again.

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

#[test]
fn refresh_asks_again_only_for_what_failed_and_once_every_30_seconds() {
    let library = |mode| {
        let mut s = AppState::new();
        let sent = reduce(&mut s, Action::SetLibraryMode(mode)).remove(0);
        (s, sent)
    };
    let opened = |uri: &str| {
        let mut s = AppState::new();
        s.artists.absorb(page(vec![artist(ARTIST)], 1));
        s.playlists.absorb(page(vec![playlist(CTX)], 1));
        s.focus = Pane::Library;
        s.lib_mode = if uri == ARTIST { LibraryMode::Artists } else { LibraryMode::Playlists };
        let sent = reduce(&mut s, Action::ActivateSelection).remove(0);
        (s, sent)
    };
    for (mut s, sent) in [
        library(LibraryMode::Playlists),
        library(LibraryMode::Artists),
        library(LibraryMode::Albums),
        opened(CTX),
        opened(ARTIST),
    ] {
        let what = format!("{sent:?}");
        assert!(command(&mut s, "refresh").is_empty(), "still loading: {what}");
        reduce(&mut s, Action::PortFailed(sent, "offline".into()));
        let mut again = command(&mut s, "refresh");
        assert_eq!(
            again.iter().map(|e| format!("{e:?}")).collect::<Vec<_>>(),
            std::slice::from_ref(&what),
            "the same call"
        );

        reduce(&mut s, Action::PortFailed(again.remove(0), "offline".into()));
        for _ in 0..50 {
            assert!(command(&mut s, "refresh").is_empty(), "too soon: {what}");
        }
        s.refreshed_at = Some(Instant::now() - Duration::from_secs(30));
        assert_eq!(command(&mut s, "refresh").len(), 1, "30 s later: {what}");
    }

    let mut s = state_with(3, 3, 0);
    s.focus = Pane::Tracks;
    s.active_context = Some("spotify:album:a".into());
    assert!(command(&mut s, "refresh").is_empty(), "loaded fine, and albums don't change");
}
