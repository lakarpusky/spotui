//! The palettes, dark and light, as ratatui styles. Single source of truth for color.

use std::sync::atomic::{AtomicBool, Ordering};

use ratatui::style::{Color, Modifier, Style};

pub struct Palette {
    /// Under the whole screen, so the theme reads the same on any terminal.
    pub ground: Color,
    pub green: Color,
    pub dim: Color,
    pub cyan: Color,
    pub amber: Color,
    /// Body text; dark in the light theme.
    pub white: Color,
    /// A lit track row (playing, or under the cursor): its ground and texts.
    pub row_bg: Color,
    pub row_fg: Color,
    pub row_time: Color,
    /// A step under `dim`.
    pub faint: Color,
    pub border: Color,
    /// Fainter than `dim`, so row dividers never compete with the text they separate.
    pub divider: Color,
    /// Where a cover isn't in yet.
    pub blank: Color,
    /// A list item's second line: library rows and artist cards.
    pub sub: Color,
    /// A track row's second line.
    pub sub_track: Color,
    /// A song that can't be played.
    pub off: Color,
}

const DARK: Palette = Palette {
    ground: Color::Rgb(18, 18, 18),
    green: Color::Rgb(67, 224, 67),
    dim: Color::Rgb(92, 107, 92),
    cyan: Color::Rgb(70, 207, 208),
    amber: Color::Rgb(227, 183, 74),
    white: Color::Rgb(194, 204, 194),
    row_bg: Color::Rgb(42, 42, 42),
    row_fg: Color::Rgb(240, 240, 240),
    row_time: Color::Rgb(160, 160, 160),
    faint: Color::Rgb(72, 84, 72),
    border: Color::Rgb(47, 59, 47),
    divider: Color::Rgb(33, 41, 33),
    blank: Color::Rgb(32, 32, 32),
    sub: Color::Rgb(92, 107, 92),
    sub_track: Color::Rgb(72, 84, 72),
    off: Color::Rgb(92, 107, 92),
};

/// Only what was seen to read badly on white differs.
/// List items swap their two grays: the title takes the second line's.
const LIGHT: Palette = Palette {
    ground: Color::Rgb(255, 255, 255),
    green: Color::Rgb(30, 158, 30),
    cyan: Color::Rgb(26, 148, 150),
    amber: Color::Rgb(150, 105, 10),
    white: DARK.dim,
    sub: DARK.white,
    sub_track: DARK.white,
    off: DARK.white,
    blank: Color::Rgb(232, 234, 232),
    divider: Color::Rgb(222, 228, 222),
    row_bg: Color::Rgb(220, 224, 220),
    row_fg: Color::Rgb(20, 20, 20),
    row_time: Color::Rgb(70, 80, 70),
    ..DARK
};

/// The light gray second lines would vanish on a lit row's gray.
const LIGHT_LIT: Palette = Palette { sub: DARK.dim, sub_track: DARK.dim, off: DARK.dim, ..LIGHT };

static IS_LIGHT: AtomicBool = AtomicBool::new(false);

/// Set by each draw, from the settings.
pub fn use_light(light: bool) {
    IS_LIGHT.store(light, Ordering::Relaxed);
}

pub fn colors() -> &'static Palette {
    if is_light() {
        &LIGHT
    } else {
        &DARK
    }
}

fn is_light() -> bool {
    IS_LIGHT.load(Ordering::Relaxed)
}

/// The colors for texts on a row, lit or not.
pub fn on(lit: bool) -> &'static Palette {
    if lit && is_light() {
        &LIGHT_LIT
    } else {
        colors()
    }
}

pub fn green() -> Style {
    Style::default().fg(colors().green)
}
pub fn green_bold() -> Style {
    green().add_modifier(Modifier::BOLD)
}
pub fn dim() -> Style {
    Style::default().fg(colors().dim)
}
pub fn divider() -> Style {
    Style::default().fg(colors().divider)
}
pub fn cyan() -> Style {
    Style::default().fg(colors().cyan)
}
pub fn amber() -> Style {
    Style::default().fg(colors().amber)
}
pub fn white() -> Style {
    Style::default().fg(colors().white)
}
/// Brings its own ground, so it's the same on both palettes.
pub fn selected() -> Style {
    Style::default().fg(Color::Rgb(141, 255, 141)).bg(Color::Rgb(20, 61, 20))
}
pub fn lit_row() -> Style {
    Style::default().fg(colors().row_fg).bg(colors().row_bg)
}
/// The cursor in search results: in the light theme, lit as a track row.
pub fn result_cursor() -> Style {
    if is_light() {
        lit_row()
    } else {
        selected()
    }
}
pub fn border(focused: bool) -> Style {
    Style::default().fg(if focused { colors().green } else { colors().border })
}
