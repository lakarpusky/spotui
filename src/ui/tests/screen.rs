//! Whole-screen checks: draw the state and read the text back.

use super::{screen, screen_sized};
use crate::app::settings::SettingsPage;
use crate::app::state::{ArtistPage, Overlay, View};
use crate::app::{reduce, Action, AppState};

#[test]
fn a_removal_waiting_for_enter_shows_its_prompt_over_anything_else() {
    let mut s = AppState::new();
    s.overlay = Overlay::Command { input: "remove trip".into() };
    s.confirm = Some(("p".into(), "Press Enter again".into()));
    s.last_error = Some("Spotify said no".into());
    let out = screen(&s);
    assert!(out.contains("⚠ Press Enter again") && out.contains("remove trip") && !out.contains("said no"), "{out}");
}

/// Drawing outside the screen is a crash, and any size can happen while resizing.
#[test]
fn every_terminal_size_draws() {
    let mut views: Vec<AppState> = (0..7).map(|_| AppState::new()).collect();
    views[1].view = View::Artist(ArtistPage::new("spotify:artist:x".into(), "x".into()));
    views[2].view = View::Settings(SettingsPage { selected: 0, artist: None });
    reduce(&mut views[3], Action::OpenSearch);
    reduce(&mut views[4], Action::OpenCommand);
    views[5].last_error = Some("a long message that has to wrap over a few lines".into());
    views[6].keys_open = true;
    for view in &views {
        for width in [0, 1, 2, 3, 20, 27, 28, 29, 50, 80] {
            (0..9).for_each(|height| drop(screen_sized(view, width, height)));
        }
    }
}
