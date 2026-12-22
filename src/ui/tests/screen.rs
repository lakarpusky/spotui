//! Whole-screen checks: draw the state and read the text back.

use super::screen;
use crate::app::AppState;

#[test]
fn a_removal_waiting_for_enter_shows_its_prompt_over_anything_else() {
    let mut s = AppState::new();
    s.overlay = crate::app::state::Overlay::Command { input: "remove trip".into() };
    s.confirm = Some(("p".into(), "Press Enter again".into()));
    s.last_error = Some("Spotify said no".into());
    let out = screen(&s);
    assert!(out.contains("⚠ Press Enter again") && out.contains("remove trip") && !out.contains("said no"), "{out}");
}
