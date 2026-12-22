//! Key -> Action resolution, keyed by the focused context. Overlays capture
//! input first (they're modal); otherwise the pane keymap applies. This is the
//! single place crossterm keys are interpreted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::model::SearchCategory;
use crate::app::state::{Overlay, Pane, View};
use crate::app::{Action, AppState};

pub fn resolve(state: &AppState, key: KeyEvent) -> Option<Action> {
    match &state.overlay {
        Overlay::Search { category, .. } => search_keys(key, *category),
        Overlay::Command { .. } => command_keys(key),
        Overlay::None => pane_keys(state, key),
    }
}

fn pane_keys(state: &AppState, key: KeyEvent) -> Option<Action> {
    use KeyCode::*;
    Some(match key.code {
        // Numbers say where you are; brackets say which list the left panel shows.
        Tab => Action::CyclePane,
        Char('1') => Action::FocusPane(Pane::Library),
        Char('2') => Action::FocusPane(Pane::Tracks),
        Char('[') => Action::SetLibraryMode(state.lib_mode.step(-1)),
        Char(']') => Action::SetLibraryMode(state.lib_mode.step(1)),

        Up | Char('k') => Action::MoveSelection(-1),
        Down | Char('j') => Action::MoveSelection(1),
        Enter if key.modifiers.contains(KeyModifiers::CONTROL) => Action::PlaySelection,
        Enter => Action::ActivateSelection,
        Esc | Backspace => Action::Back,
        Char('<') | Char(',') => Action::ResizePane(-2),
        Char('>') | Char('.') => Action::ResizePane(2),

        Char(' ') => Action::TogglePlay,
        Char('n') => Action::Next,
        Char('p') => Action::Previous,
        // The artist page is a grid of cards, so left/right move between them.
        Left | Char('h') if on_grid(state) => Action::MoveAcross(-1),
        Right | Char('l') if on_grid(state) => Action::MoveAcross(1),
        Left | Char('h') => Action::SeekBy(-5),
        Right | Char('l') => Action::SeekBy(5),
        Char('+') | Char('=') => Action::VolumeBy(5),
        Char('-') | Char('_') => Action::VolumeBy(-5),
        Char('s') => Action::ToggleShuffle,
        Char('r') => Action::CycleRepeat,
        Char('R') => Action::Reconnect,

        Char('g') => Action::GoToPlaying,
        Char('/') => Action::OpenSearch,
        Char(':') => Action::OpenCommand,
        _ if ctrl(key, 'c') => Action::Quit,
        _ => return None,
    })
}

fn on_grid(state: &AppState) -> bool {
    state.focus == Pane::Tracks && matches!(state.view, View::Artist(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::LibraryMode;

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
}

fn search_keys(key: KeyEvent, category: SearchCategory) -> Option<Action> {
    use KeyCode::*;
    Some(match key.code {
        Esc => Action::CloseSearch,
        Backspace => Action::SearchBackspace,
        Tab => Action::SearchCategory(next_category(category)),
        Up | Char('k') => Action::MoveSelection(-1),
        Down | Char('j') => Action::MoveSelection(1),
        Enter => Action::ActivateSelection,
        Char(c) => Action::SearchInput(c),
        _ => return None,
    })
}

fn command_keys(key: KeyEvent) -> Option<Action> {
    use KeyCode::*;
    Some(match key.code {
        Esc => Action::CloseOverlay,
        Enter => Action::SubmitCommand,
        Backspace => Action::CommandBackspace,
        Char(c) => Action::CommandInput(c),
        _ => return None,
    })
}

fn next_category(c: SearchCategory) -> SearchCategory {
    use SearchCategory::*;
    match c {
        Songs => Artists,
        Artists => Albums,
        Albums => Songs,
    }
}

fn ctrl(key: KeyEvent, c: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char(c)
}
