//! Leaving and coming back.

use super::*;
use crate::app::filter::{ReleaseFilter, Sort, SortBy};
use crate::app::model::{Release, ReleaseKind};
use crate::app::reducer::{bootstrap_effects, snapshot};
use crate::app::session::{Session, Shown};

/// What the next start gets, through the file's format.
fn saved(state: &AppState) -> Session {
    serde_json::from_str(&serde_json::to_string(&snapshot(state)).unwrap()).unwrap()
}

fn start(session: Session) -> (AppState, Vec<Effect>) {
    let mut s = AppState::new();
    let fx = bootstrap_effects(&mut s, session);
    (s, fx)
}

#[test]
fn the_song_comes_back_paused_where_it_was() {
    let mut s = state_with(3, 3, 1);
    s.playback.progress = Duration::from_secs(42);
    let (mut s, fx) = start(saved(&s));
    assert!(
        fx.iter().any(|e| matches!(e, Effect::Play { paused: true, position_ms: 42_000, track, .. }
            if track == "spotify:track:1")),
        "{fx:?}"
    );
    // A song that can't load mustn't start the next one.
    for _ in 0..2 {
        let fx = reduce(&mut s, Action::PlaybackFailed("spotify:track:1".into(), "gone".into()));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Play { paused: false, .. })), "{fx:?}");
    }
    assert!(!s.playback.is_playing);
}

#[test]
fn a_playlist_page_returns_sorted_and_waits_for_the_playlist_list() {
    let mut s = state_with(3, 3, 0);
    s.tracks.sort = Some(Sort { by: SortBy::Title, desc: true });
    s.tracks.selected = 2;
    s.tracks_filter = "t".into();
    let (mut s, fx) = start(saved(&s));
    assert_eq!(fetched_tracks_at(&fx), None, "its snapshot isn't known yet: {fx:?}");

    let fx = reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist(CTX)], 1)));
    assert_eq!(fetched_tracks_at(&fx), Some(0));
    load(&mut s, CTX, 3);
    assert_eq!(s.tracks.sort, Some(Sort { by: SortBy::Title, desc: true }));
    assert_eq!((s.tracks_filter.as_str(), s.tracks.selected), ("t", 2));
}

#[test]
fn a_search_opens_on_liked_songs_and_keeps_the_song() {
    let mut s = state_with(3, 3, 0);
    s.active_context = Some("spotui:search".into());
    s.back = vec!["spotui:search".into()];
    let session = saved(&s);
    assert_eq!((&session.page, &session.trail), (&Shown::Home, &vec![]));
    assert!(session.song.is_some());

    s.active_context = Some(CTX.into());
    reduce(&mut s, Action::OpenSearch);
    assert_eq!(saved(&s).page, Shown::Home, "the search box counts too");
}

#[test]
fn an_artist_filter_returns_without_reading_its_own_listing() {
    let release = |i: usize, kind| Release {
        uri: format!("spotify:album:{i}"),
        name: format!("r{i}"),
        kind,
        year: None,
        track_count: 1,
        cover_url: None,
    };
    let releases = || {
        page(vec![release(0, ReleaseKind::Album), release(1, ReleaseKind::Single), release(2, ReleaseKind::Single)], 3)
    };
    let mut s = AppState::new();
    let mut artist_page = ArtistPage::new(ARTIST.into(), "X".into());
    artist_page.add_releases(None, releases());
    artist_page.filter = ReleaseFilter::Singles;
    artist_page.selected = 1;
    s.view = View::Artist(artist_page);

    let (mut s, fx) = start(saved(&s));
    let asked = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::FetchReleases { .. })).count();
    assert_eq!(asked(&fx), 1, "{fx:?}");
    let fx = reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, releases()));
    assert_eq!(asked(&fx), 0, "{fx:?}");
    let View::Artist(shown) = &s.view else { panic!() };
    assert_eq!((shown.name.as_str(), shown.filter, shown.selected), ("X", ReleaseFilter::Singles, 1));
}
