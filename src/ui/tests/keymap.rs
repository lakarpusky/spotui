//! Key → `Action`: the one place keys are interpreted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::state::{LibraryMode, Pane};
use crate::app::{Action, AppState};
use crate::ui::keymap::resolve;

fn press(state: &AppState, c: char) -> Option<Action> {
    resolve(state, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

#[test]
fn enter_opens_ctrl_enter_plays_esc_goes_back() {
    let s = AppState::new();
    let key = |m| resolve(&s, KeyEvent::new(KeyCode::Enter, m));
    assert!(matches!(key(KeyModifiers::NONE), Some(Action::ActivateSelection)));
    assert!(matches!(key(KeyModifiers::CONTROL), Some(Action::PlaySelection)));
    assert!(matches!(resolve(&s, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), Some(Action::Back)));
}

#[test]
fn one_focuses_the_left_panel_whatever_it_shows() {
    let mut s = AppState::new();
    s.lib_mode = LibraryMode::Albums;
    assert!(matches!(press(&s, '1'), Some(Action::FocusPane(Pane::Library))));
}

#[test]
fn brackets_cycle_the_left_list_both_ways() {
    let mut s = AppState::new();
    let mut seen = vec![];
    for _ in 0..3 {
        let Some(Action::SetLibraryMode(m)) = press(&s, ']') else { panic!("] switches the list") };
        seen.push(m);
        s.lib_mode = m;
    }
    assert_eq!(seen, [LibraryMode::Artists, LibraryMode::Albums, LibraryMode::Playlists]);
    assert!(matches!(press(&s, '['), Some(Action::SetLibraryMode(LibraryMode::Albums))));
    assert!(press(&s, '3').is_none() && press(&s, '4').is_none(), "3/4 retired");
}
