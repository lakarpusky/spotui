//! Key -> Action resolution, keyed by the focused context. Overlays capture
//! input first (they're modal); otherwise the pane keymap applies. This is the
//! single place crossterm keys are interpreted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::model::SearchCategory;
use crate::app::state::{Overlay, Pane};
use crate::app::{Action, AppState};

pub fn resolve(state: &AppState, key: KeyEvent) -> Option<Action> {
    match &state.overlay {
        Overlay::Search { category, .. } => search_keys(key, *category),
        Overlay::Command { .. } => command_keys(key),
        Overlay::None => pane_keys(state, key),
    }
}

fn pane_keys(_state: &AppState, key: KeyEvent) -> Option<Action> {
    use KeyCode::*;
    Some(match key.code {
        Tab => Action::CyclePane,
        Char('1') => Action::SetLibraryMode(crate::app::state::LibraryMode::Playlists),
        Char('2') => Action::FocusPane(Pane::Tracks),
        Char('3') => Action::SetLibraryMode(crate::app::state::LibraryMode::Artists),
        Char('4') => Action::SetLibraryMode(crate::app::state::LibraryMode::Albums),

        Up | Char('k') => Action::MoveSelection(-1),
        Down | Char('j') => Action::MoveSelection(1),
        Enter => Action::ActivateSelection,
        Esc | Backspace => Action::Back,
        Char('<') | Char(',') => Action::ResizePane(-2),
        Char('>') | Char('.') => Action::ResizePane(2),

        Char(' ') => Action::TogglePlay,
        Char('n') => Action::Next,
        Char('p') => Action::Previous,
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
