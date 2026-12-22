//! Whole-screen checks: draw the state and read the text back.

use super::{screen, track};
use crate::app::AppState;

#[test]
fn the_bar_shows_shuffle_and_repeat() {
    use crate::app::model::RepeatMode;
    let mut s = AppState::new();
    s.playback.track = Some(track(1));
    let bar = |s: &AppState| screen(s).lines().rev().find(|l| l.contains('⇄')).unwrap_or_default().to_string();
    let off = bar(&s);
    assert!(off.contains("⇄  ↻ "), "{off}");
    s.playback.repeat = RepeatMode::Track;
    assert!(bar(&s).contains("⇄  ↻₁"), "repeat one is marked");
}

#[test]
fn artist_rows_say_artist_until_their_releases_are_known() {
    let mut s = AppState::new();
    s.lib_mode = crate::app::state::LibraryMode::Artists;
    s.artists.absorb(crate::app::ports::Page {
        items: vec![crate::app::model::Artist { uri: "spotify:artist:a".into(), name: "Nas".into() }],
        offset: 0,
        total: 1,
    });
    assert!(screen(&s).contains("Artist"), "placeholder");
    s.release_totals.put("spotify:artist:a", 21);
    assert!(screen(&s).contains("21 releases"));
}

#[test]
fn the_library_title_keeps_1_and_brackets_point_at_the_other_lists() {
    use crate::app::state::LibraryMode;
    let mut s = AppState::new();
    s.lib_mode = LibraryMode::Artists;
    let out = screen(&s);
    assert!(out.contains("[1] ARTISTS"), "{out}");
    let row = out.lines().find(|l| l.contains("[ Playlists")).expect("switcher row");
    assert!(row.contains("Albums ]"), "{row}");
}

#[test]
fn the_bar_says_where_the_song_plays_from_and_g_returns_to_it() {
    let mut s = AppState::new();
    s.playback.track = Some(track(1));
    s.playing_context = Some(crate::app::model::LIKED_URI.into());
    s.playing_name = Some("Liked Songs".into());
    s.active_context = Some("spotify:album:x".into());
    s.keys_open = true;
    let out = screen(&s);
    assert!(out.contains("Liked Songs ▸ "), "{out}");
    assert!(out.contains("g Now playing"), "{out}");

    // Back on the playing list: no hint needed.
    s.active_context = s.playing_context.clone();
    assert!(!screen(&s).contains("Now playing"));
}

#[test]
fn the_keys_float_only_when_asked_for() {
    use crate::app::{reduce, Action};
    let mut s = AppState::new();
    let closed = screen(&s);
    assert_eq!(closed.matches("? Keys").count(), 1, "on the main panel only: {closed}");
    assert!(!closed.contains("Shuffle"));

    reduce(&mut s, Action::ToggleKeys);
    let open = screen(&s);
    assert!(open.contains("Shuffle") && !open.contains("MOVE"), "{open}");
    // Over the list's bottom: the screen keeps every row for the panels.
    assert!(open.lines().last().is_some_and(|l| l.contains('└')), "{open}");

    reduce(&mut s, Action::ToggleKeys);
    assert!(!screen(&s).contains("Shuffle"));
}
