//! Key -> Intent resolution, keyed by the focused context. Overlays capture
//! input first (they're modal); otherwise the pane keymap applies. This is the
//! single place crossterm keys are interpreted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::model::SearchCategory;
use crate::app::nav::{Overlay, Pane, Screen};
use crate::app::settings::ViewMode;
use crate::app::{App, Intent};

pub fn resolve(state: &App, key: KeyEvent) -> Option<Intent> {
    if ctrl(key, 'c') {
        return Some(Intent::Quit);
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

/// While a browser login has the terminal nothing of the app is seen: only R and
/// Ctrl-C act.
pub fn resolve_aside(key: KeyEvent) -> Option<Intent> {
    if ctrl(key, 'c') {
        return Some(Intent::Quit);
    }
    let held = key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
    (key.code == KeyCode::Char('R') && !held).then_some(Intent::Reconnect)
}

fn pane_keys(state: &App, key: KeyEvent) -> Option<Intent> {
    use KeyCode::*;
    Some(match key.code {
        // Numbers say where you are; brackets say which list the left panel shows.
        Tab => Intent::CyclePane,
        Char('1') => Intent::FocusPane(Pane::Library),
        Char('2') => Intent::FocusPane(Pane::Tracks),
        Char('[') => Intent::SetLibraryMode(state.nav.lib_mode.step(-1)),
        Char(']') => Intent::SetLibraryMode(state.nav.lib_mode.step(1)),

        Up | Char('k') => Intent::MoveSelection(-1),
        Down | Char('j') => Intent::MoveSelection(1),
        Enter if key.modifiers.contains(KeyModifiers::CONTROL) => Intent::PlaySelection,
        Enter => Intent::ActivateSelection,
        // Ctrl+Enter for terminals that send it as a plain Enter.
        Char('P') if state.nav.focus == Pane::Tracks && matches!(state.nav.screen, Screen::Artist(_)) => {
            Intent::PlaySelection
        }
        Esc | Backspace if state.nav.keys_open => Intent::ToggleKeys,
        Esc | Backspace => Intent::Back,
        Char('<') | Char(',') => Intent::ResizePane(-2),
        Char('>') | Char('.') => Intent::ResizePane(2),

        Char(' ') => Intent::TogglePlay,
        Char('n') => Intent::Next,
        Char('p') => Intent::Previous,
        // Between an artist page's cards, or a setting's values.
        Left | Char('h') if takes_across(state) => Intent::MoveAcross(-1),
        Right | Char('l') if takes_across(state) => Intent::MoveAcross(1),
        Left | Char('h') => Intent::SeekBy(-5),
        Right | Char('l') => Intent::SeekBy(5),
        Char('+') | Char('=') => Intent::VolumeBy(5),
        Char('-') | Char('_') => Intent::VolumeBy(-5),
        Char('s') => Intent::ToggleShuffle,
        Char('r') => Intent::CycleRepeat,
        Char('R') => Intent::Reconnect,

        Char('g') => Intent::GoToPlaying,
        Char('/') => Intent::OpenSearch,
        Char(':') => Intent::OpenCommand,
        Char('?') => Intent::ToggleKeys,
        _ => return None,
    })
}

/// Left/right belong to the page shown instead of seeking.
fn takes_across(state: &App) -> bool {
    let across = match state.nav.screen {
        Screen::Artist(_) => state.settings.artist_view == ViewMode::Grid,
        Screen::Settings { .. } => true,
        Screen::Tracks(_) => false,
    };
    state.nav.focus == Pane::Tracks && across
}

fn search_keys(key: KeyEvent, category: SearchCategory) -> Option<Intent> {
    use KeyCode::*;
    Some(match key.code {
        Esc => Intent::CloseSearch,
        Backspace => Intent::SearchBackspace,
        Tab => Intent::SearchCategory(next_category(category)),
        Up => Intent::MoveSelection(-1),
        Down => Intent::MoveSelection(1),
        Enter => Intent::ActivateSelection,
        Char(c) => Intent::SearchInput(c),
        _ => return None,
    })
}

fn command_keys(key: KeyEvent) -> Option<Intent> {
    use KeyCode::*;
    Some(match key.code {
        Esc => Intent::CloseOverlay,
        Enter => Intent::SubmitCommand,
        Backspace => Intent::CommandBackspace,
        Char(c) => Intent::CommandInput(c),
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
