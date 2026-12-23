//! The locked palette, as ratatui styles. Single source of truth for color.

use ratatui::style::{Color, Modifier, Style};

pub const GREEN: Color = Color::Rgb(67, 224, 67);
pub const DIM: Color = Color::Rgb(92, 107, 92);
pub const CYAN: Color = Color::Rgb(70, 207, 208);
pub const AMBER: Color = Color::Rgb(227, 183, 74);
pub const WHITE: Color = Color::Rgb(194, 204, 194);
pub const SEL_BG: Color = Color::Rgb(20, 61, 20);
/// A lit track row (playing, or under the cursor): its ground and texts.
pub const ROW_BG: Color = Color::Rgb(42, 42, 42);
pub const ROW_FG: Color = Color::Rgb(240, 240, 240);
pub const ROW_TIME: Color = Color::Rgb(160, 160, 160);
/// A track row's second line: a step under `DIM`.
pub const FAINT: Color = Color::Rgb(72, 84, 72);
pub const BORDER: Color = Color::Rgb(47, 59, 47);
/// Fainter than `DIM`, so row dividers never compete with the text they separate.
pub const DIVIDER: Color = Color::Rgb(33, 41, 33);

pub fn green() -> Style {
    Style::default().fg(GREEN)
}
pub fn green_bold() -> Style {
    Style::default().fg(GREEN).add_modifier(Modifier::BOLD)
}
pub fn dim() -> Style {
    Style::default().fg(DIM)
}
pub fn divider() -> Style {
    Style::default().fg(DIVIDER)
}
pub fn cyan() -> Style {
    Style::default().fg(CYAN)
}
pub fn amber() -> Style {
    Style::default().fg(AMBER)
}
pub fn white() -> Style {
    Style::default().fg(WHITE)
}
pub fn selected() -> Style {
    Style::default().fg(Color::Rgb(141, 255, 141)).bg(SEL_BG)
}
pub fn lit_row() -> Style {
    Style::default().fg(ROW_FG).bg(ROW_BG)
}
pub fn playing() -> Style {
    Style::default().fg(Color::Rgb(91, 255, 91)).bg(SEL_BG)
}
pub fn border(focused: bool) -> Style {
    Style::default().fg(if focused { GREEN } else { BORDER })
}
