//! Key → `Action`: the one place keys are interpreted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{Action, AppState};
use crate::ui::keymap::resolve;

fn press(state: &AppState, c: char) -> Option<Action> {
    resolve(state, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

#[test]
fn question_mark_toggles_the_keys_and_esc_closes_them_first() {
    let mut s = AppState::new();
    // Shift+/ arrives as '?', with or without the Shift flag.
    for m in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
        assert!(matches!(resolve(&s, KeyEvent::new(KeyCode::Char('?'), m)), Some(Action::ToggleKeys)));
    }
    assert!(matches!(press(&s, '/'), Some(Action::OpenSearch)));
    s.keys_open = true;
    assert!(matches!(resolve(&s, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), Some(Action::ToggleKeys)));
    assert!(matches!(press(&s, 'n'), Some(Action::Next)), "the panel isn't modal");
}

#[test]
fn keys_with_a_meaning_elsewhere_are_typed_in_search_and_commands() {
    let mut s = AppState::new();
    s.overlay = crate::app::state::Overlay::Command { input: String::new() };
    for c in ['?', 'j', 'k'] {
        assert!(matches!(press(&s, c), Some(Action::CommandInput(t)) if t == c), "{c}");
    }
    s.overlay = crate::app::state::Overlay::Search {
        query: String::new(),
        category: crate::app::model::SearchCategory::Songs,
        results: crate::app::model::Loadable::NotLoaded,
        selected: 0,
        total: 0,
        fetched: 0,
        loading_more: false,
    };
    for c in ['?', 'j', 'k'] {
        assert!(matches!(press(&s, c), Some(Action::SearchInput(t)) if t == c), "{c}");
    }
}

#[test]
fn ctrl_with_a_letter_isnt_the_letter() {
    let mut s = AppState::new();
    let ctrl = |s: &AppState, c| resolve(s, KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    assert!(ctrl(&s, 's').is_none());
    s.overlay = crate::app::state::Overlay::Command { input: String::new() };
    assert!(ctrl(&s, 'w').is_none());
    assert!(matches!(ctrl(&s, 'c'), Some(Action::Quit)));
}
