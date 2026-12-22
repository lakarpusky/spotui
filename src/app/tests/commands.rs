//! The `:` command line: known commands and what a wrong one says.

use super::*;

#[test]
fn a_known_command_missing_its_value_shows_how_to_use_it() {
    let mut s = AppState::new();
    command(&mut s, "vol");
    assert_eq!(s.last_error.as_deref(), Some("Usage: :vol <0-100>"));
    command(&mut s, "vol loud");
    assert_eq!(s.last_error.as_deref(), Some("Usage: :vol <0-100>"));
    command(&mut s, "new");
    assert_eq!(s.last_error.as_deref(), Some("Usage: :new <playlist name>"));
}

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
