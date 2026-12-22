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

#[test]
fn a_filtered_library_list_names_its_filter_and_says_when_nothing_matches() {
    use crate::app::model::Artist;
    use crate::app::state::LibraryMode;
    let mut s = AppState::new();
    s.lib_mode = LibraryMode::Artists;
    let artist = |id: &str, name: &str| Artist { uri: format!("spotify:artist:{id}"), name: name.into() };
    s.artists.absorb(crate::app::ports::Page { items: vec![artist("a", "Nas"), artist("b", "The Beatles")], offset: 0, total: 2 });
    s.lib_filters[LibraryMode::Artists.index()] = "beat".into();
    let out = screen(&s);
    assert!(out.contains("[1] ARTISTS · “beat”"), "{out}");
    assert!(out.contains("The Beatles") && !out.contains("Nas"), "{out}");

    s.lib_filters[LibraryMode::Artists.index()] = "zz".into();
    assert!(screen(&s).contains("No matches"));
    s.artists.total = 80;
    let out = screen(&s);
    assert!(out.contains("No matches loaded") && out.contains("↓ for more"), "{out}");
}

#[test]
fn a_filtered_track_list_names_its_filter_and_says_when_nothing_matches() {
    let mut s = AppState::new();
    s.active_context = Some("spotify:album:x".into());
    s.tracks.absorb(crate::app::ports::Page { items: vec![track(1), track(2)], offset: 0, total: 2 });
    s.tracks_filter = "song 2".into();
    let out = screen(&s);
    assert!(out.contains("· “song 2”"), "{out}");
    assert!(out.contains("Song 2") && !out.contains("Song 1"), "{out}");
    let row = out.lines().find(|l| l.contains("Song 2")).unwrap_or_default();
    assert!(row.trim_start_matches(['│', ' ']).starts_with("1 "), "numbered as shown: {row}");
    s.tracks_filter = "zz".into();
    assert!(screen(&s).contains("No matches"));
}

#[test]
fn a_saved_album_is_marked_in_its_title() {
    let mut s = AppState::new();
    s.active_context = Some("spotify:album:x".into());
    s.tracks.absorb(crate::app::ports::Page { items: vec![track(1)], offset: 0, total: 1 });
    assert!(!screen(&s).contains('✓'));
    s.saved.insert("spotify:album:x".into(), true);
    let out = screen(&s);
    assert!(out.lines().any(|l| l.contains("[2]") && l.contains(" ✓ · 1 tracks")), "{out}");
}

#[test]
fn a_removal_waiting_for_enter_shows_its_prompt_over_anything_else() {
    let mut s = AppState::new();
    s.overlay = crate::app::state::Overlay::Command { input: "remove trip".into() };
    s.confirm = Some(("p".into(), "Press Enter again".into()));
    s.last_error = Some("Spotify said no".into());
    let out = screen(&s);
    assert!(out.contains("⚠ Press Enter again") && out.contains("remove trip") && !out.contains("said no"), "{out}");
}

#[test]
fn a_confirmation_floats_like_an_error_with_its_action_icon() {
    let mut s = AppState::new();
    s.notice = Some(("♥", "Liked “Song 1”".into()));
    let out = screen(&s);
    assert!(out.contains("♥ Liked “Song 1”") && !out.contains('⚠'), "{out}");
    s.last_error = Some("Spotify said no".into());
    let out = screen(&s);
    assert!(out.contains("⚠ Spotify said no") && !out.contains("Liked"), "an error wins: {out}");
}
