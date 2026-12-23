//! The `:` command line: `:new`, and names that look like filters.

use super::artist_page::{on_artist_page, release};
use super::*;
use crate::app::settings::ViewMode;

#[test]
fn a_new_playlist_joins_the_library_under_liked_songs_at_no_cost() {
    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist(model::LIKED_URI), playlist("a")], 2)));
    s.playlists.selected = 1;
    let made = Playlist { name: "Mix".into(), ..playlist("new") };
    assert!(reduce(&mut s, Action::CreatedPlaylist(made)).is_empty());
    assert_eq!(s.notice, Some(("+", "Created “Mix”".into())));
    let uris: Vec<&str> = s.playlists.items.iter().map(|p| p.uri.as_str()).collect();
    assert_eq!(uris, [model::LIKED_URI, "new", "a"]);
    assert_eq!((s.playlists.selected, s.playlists.total), (2, 3), "the cursor stays on its playlist");
    assert!(s.playlist_lengths.is_fresh("new"), "empty: no length call");
}

#[test]
fn a_slash_in_another_command_is_not_a_filter() {
    let mut s = AppState::new();
    let fx = command(&mut s, "new AC/DC");
    assert!(matches!(&fx[..], [Effect::CreatePlaylist { name }] if name == "AC/DC"), "{fx:?}");
}

#[test]
fn player_commands_do_what_their_keys_do() {
    let mut s = state_with(5, 5, 0);
    assert!(matches!(&command(&mut s, "play")[..], [Effect::Resume]));
    assert!(command(&mut s, "play").is_empty(), "already playing");

    s.last_sync = Instant::now() - Duration::from_secs(30);
    assert!(matches!(&command(&mut s, "pause")[..], [Effect::Pause]));
    assert!(s.playback.progress >= Duration::from_secs(30), "the bar stays where the song stopped");
    assert!(command(&mut s, "pause").is_empty(), "already paused");

    command(&mut s, "shuffle");
    let next = s.shuffle_order[1];
    assert_eq!(s.queue[0].uri, track(next).uri, "the next song shown is the one that plays");
}

#[test]
fn each_view_takes_its_own_layouts_and_keeps_them() {
    let mut s = state_with(3, 3, 0);
    command(&mut s, "view:compact");
    command(&mut s, "view:grid");
    assert_eq!(s.settings().track_view, ViewMode::Compact, "no grid of songs");

    let mut s = on_artist_page(vec![release("a", model::ReleaseKind::Album)], 1);
    command(&mut s, "view:list");
    command(&mut s, "view:compact");
    assert_eq!(s.settings().artist_view, ViewMode::List, "no compact artist page");
    assert_eq!(s.settings().track_view, ViewMode::List, "each keeps its own");
}
