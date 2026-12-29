//! Key -> Action resolution, keyed by the focused context. Overlays capture
//! input first (they're modal); otherwise the pane keymap applies. This is the
//! single place crossterm keys are interpreted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::model::SearchCategory;
use crate::app::nav::{Overlay, Pane, Screen};
use crate::app::settings::ViewMode;
use crate::app::{Action, AppState};

pub fn resolve(state: &AppState, key: KeyEvent) -> Option<Action> {
    if ctrl(key, 'c') {
        return Some(Action::Quit);
    }
    // Ctrl+S isn't `s`. With Alt it may be a character, on some layouts.
    let shortcut = key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
    if matches!(key.code, KeyCode::Char(_)) && shortcut && !key.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    match &state.nav.overlay {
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
        Char('[') => Action::SetLibraryMode(state.nav.lib_mode.step(-1)),
        Char(']') => Action::SetLibraryMode(state.nav.lib_mode.step(1)),

        Up | Char('k') => Action::MoveSelection(-1),
        Down | Char('j') => Action::MoveSelection(1),
        Enter if key.modifiers.contains(KeyModifiers::CONTROL) => Action::PlaySelection,
        Enter => Action::ActivateSelection,
        // Ctrl+Enter for terminals that send it as a plain Enter.
        Char('P') if state.nav.focus == Pane::Tracks && matches!(state.nav.screen, Screen::Artist(_)) => {
            Action::PlaySelection
        }
        Esc | Backspace if state.nav.keys_open => Action::ToggleKeys,
        Esc | Backspace => Action::Back,
        Char('<') | Char(',') => Action::ResizePane(-2),
        Char('>') | Char('.') => Action::ResizePane(2),

        Char(' ') => Action::TogglePlay,
        Char('n') => Action::Next,
        Char('p') => Action::Previous,
        // Between an artist page's cards, or a setting's values.
        Left | Char('h') if takes_across(state) => Action::MoveAcross(-1),
        Right | Char('l') if takes_across(state) => Action::MoveAcross(1),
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
        Char('?') => Action::ToggleKeys,
        _ => return None,
    })
}

/// Left/right belong to the page shown instead of seeking.
fn takes_across(state: &AppState) -> bool {
    let across = match state.nav.screen {
        Screen::Artist(_) => state.settings.artist_view == ViewMode::Grid,
        Screen::Settings { .. } => true,
        Screen::Tracks(_) => false,
    };
    state.nav.focus == Pane::Tracks && across
}

fn search_keys(key: KeyEvent, category: SearchCategory) -> Option<Action> {
    use KeyCode::*;
    Some(match key.code {
        Esc => Action::CloseSearch,
        Backspace => Action::SearchBackspace,
        Tab => Action::SearchCategory(next_category(category)),
        Up => Action::MoveSelection(-1),
        Down => Action::MoveSelection(1),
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
