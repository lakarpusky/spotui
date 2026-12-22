//! `:go:artist` and `:go:album`: from the song under the cursor to its artist
//! or album, and Esc back to the same song.

use super::*;

const ALBUM: &str = "spotify:album:a";

/// Tracks `ids`, all by X (ARTIST) on ALBUM.
fn songs(ids: std::ops::Range<usize>) -> Vec<Track> {
    ids.map(|i| Track {
        artists: vec!["X".into(), "Guest".into()],
        artist_uri: Some(ARTIST.into()),
        album: "Blue".into(),
        album_uri: Some(ALBUM.into()),
        ..track(i)
    })
    .collect()
}

/// `list` open with 5 songs, the cursor on song 3.
fn on_song_3(list: &str) -> AppState {
    let mut s = AppState::new();
    s.active_context = Some(list.into());
    s.tracks.absorb(page(songs(0..5), 5));
    s.tracks.selected = 3;
    s.focus = Pane::Tracks;
    s
}

fn picked(s: &AppState) -> &str {
    &s.tracks.items[s.tracks.selected].uri
}

/// Track pages asked for: their offsets.
fn read(fx: &[Effect]) -> Vec<u32> {
    fx.iter().filter_map(|e| if let Effect::FetchTracks { offset, .. } = e { Some(*offset) } else { None }).collect()
}

#[test]
fn go_album_opens_it_on_the_same_song_and_esc_returns_to_the_list() {
    for list in [CTX, model::LIKED_URI, "spotui:search"] {
        let mut s = on_song_3(list);
        let fx = command(&mut s, "go:album");
        assert_eq!((read(&fx), s.active_context.as_deref()), (vec![0], Some(ALBUM)));
        reduce(&mut s, Action::LoadedTracks(ALBUM.into(), page(songs(2..12), 10)));
        assert_eq!(picked(&s), "spotify:track:3");

        // Even long after: the list would be stale if opened anew.
        s.track_cache.age(list, Duration::from_secs(3600));
        assert!(reduce(&mut s, Action::Back).is_empty(), "0 calls");
        assert_eq!((s.active_context.as_deref(), picked(&s)), (Some(list), "spotify:track:3"));
        assert!(s.back.is_empty());

        assert!(read(&command(&mut s, "go:album")).is_empty(), "{list}: in memory now");
        assert_eq!(picked(&s), "spotify:track:3");
    }
}

#[test]
fn go_artist_opens_the_main_artist_named_from_the_song() {
    let mut s = on_song_3(CTX);
    let fx = command(&mut s, "go:artist");
    assert!(fx.iter().any(|e| matches!(e, Effect::FetchReleases { uri, offset: 0, .. } if uri == ARTIST)), "{fx:?}");
    assert!(matches!(&s.view, View::Artist(p) if p.uri == ARTIST && p.name == "X"));
    assert!(reduce(&mut s, Action::Back).is_empty());
    assert!(matches!(s.view, View::Tracks));
    assert_eq!((s.active_context.as_deref(), picked(&s)), (Some(CTX), "spotify:track:3"));
}

#[test]
fn esc_goes_back_one_page_at_a_time() {
    let mut s = on_song_3(CTX);
    command(&mut s, "go:album");
    reduce(&mut s, Action::LoadedTracks(ALBUM.into(), page(songs(0..5), 5)));
    command(&mut s, "go:artist");
    assert_eq!(s.back, [CTX, ALBUM]);
    reduce(&mut s, Action::Back);
    assert_eq!(s.active_context.as_deref(), Some(ALBUM));
    reduce(&mut s, Action::Back);
    assert_eq!(s.active_context.as_deref(), Some(CTX));
    assert!(reduce(&mut s, Action::Back).is_empty());
    assert_eq!(s.active_context.as_deref(), Some(CTX), "nothing further back");
}

#[test]
fn a_song_deep_in_a_long_album_is_read_up_to_unless_the_user_moves() {
    let open = || {
        let mut s = on_song_3(CTX);
        command(&mut s, "go:album");
        let fx = reduce(&mut s, Action::LoadedTracks(ALBUM.into(), page(songs(100..150), 120)));
        assert_eq!(read(&fx), [50]);
        s
    };
    let mut s = open();
    let fx = reduce(&mut s, Action::LoadedTracks(ALBUM.into(), page_at(songs(0..50), 120, 50)));
    assert!(read(&fx).is_empty(), "found: no more calls");
    assert_eq!(picked(&s), "spotify:track:3");

    let mut s = open();
    reduce(&mut s, Action::MoveSelection(1));
    reduce(&mut s, Action::LoadedTracks(ALBUM.into(), page_at(songs(0..50), 120, 50)));
    assert_eq!(s.tracks.selected, 1, "where the user put it");
}

#[test]
fn go_says_why_when_it_cant() {
    let mut s = on_song_3(CTX);
    s.tracks.items[3].album_uri = None;
    s.tracks.items[3].artist_uri = None;
    let says = |s: &mut AppState, line: &str, why: &str| {
        let shown = s.active_context.clone();
        assert!(command(s, line).is_empty(), ":{line}");
        assert_eq!(s.last_error.as_deref(), Some(why), ":{line}");
        assert!(s.active_context == shown && s.back.is_empty(), "nothing opened");
    };
    says(&mut s, "go:album", "“t3” has no album page on Spotify.");
    says(&mut s, "go:artist", "“t3” has no artist page on Spotify.");
    for line in ["go", "go:", "go artist", "go:albums", "go:album Blue"] {
        says(&mut s, line, "Usage: :go:artist or :go:album");
    }
    s.focus = Pane::Library;
    says(&mut s, "go:album", "Put the cursor on a song first.");
    let mut s = on_song_3(ALBUM);
    says(&mut s, "go:album", "You're already on “Blue”.");
}

#[test]
fn a_playlist_removed_meanwhile_is_no_longer_behind_esc() {
    let mut s = on_song_3(CTX);
    s.playlists.absorb(page(vec![playlist(CTX)], 1));
    command(&mut s, "go:artist");
    reduce(&mut s, Action::Edited(crate::app::action::Edit::Remove(playlist(CTX))));
    assert!(s.back.is_empty());
    assert!(reduce(&mut s, Action::Back).is_empty());
    assert!(matches!(s.view, View::Artist(_)));
}
