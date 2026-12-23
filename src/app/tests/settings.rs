//! The settings page (`:settings`): the list behind it must stay untouched.

use super::*;
use crate::app::settings::{CoverEra, Quality, Settings, ViewMode};

#[test]
fn keys_and_commands_on_the_page_never_reach_the_list_behind_it() {
    // On the last loaded song of a longer list, where moving down would page in.
    let mut s = state_with(50, 200, 0);
    s.playlists.absorb(page(vec![playlist(CTX)], 1));
    s.tracks.selected = 49;
    command(&mut s, "settings");

    assert!(reduce(&mut s, Action::ActivateSelection).is_empty());
    assert!(reduce(&mut s, Action::PlaySelection).is_empty());
    reduce(&mut s, Action::MoveSelection(1));
    assert!(!settle(&mut s).iter().any(|e| matches!(e, Effect::FetchTracks { .. })));
    for line in ["remove", "save", "follow", "go:artist", "go:album", "refresh", "/t1"] {
        assert!(command(&mut s, line).is_empty(), ":{line} acted on the hidden list");
    }
    assert!(s.confirm.is_none() && s.tracks_filter.is_empty());

    assert!(reduce(&mut s, Action::Back).is_empty());
    assert!(matches!(s.view, View::Tracks));
    assert_eq!((s.active_context.as_deref(), s.tracks.selected), (Some(CTX), 49));
}

#[test]
fn esc_returns_to_the_artist_page_without_a_call() {
    let mut s = AppState::new();
    s.artists.absorb(page(vec![artist(ARTIST)], 1));
    s.lib_mode = LibraryMode::Artists;
    s.focus = Pane::Library;
    reduce(&mut s, Action::ActivateSelection);
    let release = |i: usize| model::Release {
        uri: format!("spotify:album:{i}"),
        name: format!("a{i}"),
        kind: model::ReleaseKind::Album,
        year: None,
        track_count: 9,
        cover_url: None,
    };
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, page((0..3).map(release).collect(), 3)));
    reduce(&mut s, Action::MoveAcross(2));

    command(&mut s, "settings");
    command(&mut s, "settings");
    assert!(reduce(&mut s, Action::Back).is_empty());
    assert!(matches!(&s.view, View::Artist(p) if p.uri == ARTIST && p.selected == 2));
}

#[test]
fn a_small_window_never_forgets_the_chosen_library_width() {
    let mut s = AppState::with_settings(Settings { lib_width: 42, ..Default::default() });
    s.focus = Pane::Library;
    let window = |s: &mut AppState, library_max, one_pane| reduce(s, Action::Layout { library_max, one_pane });
    window(&mut s, 26, false);
    reduce(&mut s, Action::ResizePane(2));
    assert_eq!((s.library_width(), s.settings().lib_width), (26, 42), "nothing wider to show");
    window(&mut s, 60, true);
    reduce(&mut s, Action::ResizePane(-2));
    assert_eq!(s.library_width(), 42, "one pane has no edge to move");
    window(&mut s, 26, false);
    reduce(&mut s, Action::ResizePane(-2));
    assert_eq!(s.settings().lib_width, 24, "narrower from what's on screen");
}

#[test]
fn what_changes_is_what_gets_saved() {
    let mut s = AppState::with_settings(Settings { volume: 40, ..Default::default() });
    assert_eq!(s.settings(), Settings { volume: 40, ..Default::default() });
    reduce(&mut s, Action::VolumeBy(-5));
    command(&mut s, "settings");
    for change in [1, -1, 1, 1, 1, 1, 1, 1, 1] {
        reduce(&mut s, Action::MoveAcross(change));
        reduce(&mut s, Action::MoveSelection(1));
    }
    let saved = Settings {
        volume: 35,
        shuffle: true,
        repeat: RepeatMode::Track,
        lib_width: 28,
        quality: Quality::Kbps320,
        track_view: ViewMode::Compact,
        artist_view: ViewMode::List,
        album_column: false,
        time_column: false,
        cover_era: CoverEra::Semi,
    };
    assert_eq!(s.settings(), saved);
}
