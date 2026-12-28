//! UI tests: key bindings, text helpers, labels, and a few whole-screen
//! checks drawn into ratatui's in-memory `TestBackend`.

use crate::app::AppState;
use crate::ui::render::{draw, Viewports};

mod background;
mod keymap;
mod labels;
mod screen;
mod text;

fn screen(state: &AppState) -> String {
    screen_sized(state, 140, 30)
}

fn screen_sized(state: &AppState, width: u16, height: u16) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    term.draw(|f| draw(f, state, &mut Viewports::default())).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}
