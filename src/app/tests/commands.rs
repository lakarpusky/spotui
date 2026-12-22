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
fn a_slash_in_another_command_is_not_a_filter() {
    let mut s = AppState::new();
    let fx = command(&mut s, "new AC/DC");
    assert!(matches!(&fx[..], [Effect::CreatePlaylist { name }] if name == "AC/DC"), "{fx:?}");
}
