//! The palettes, dark and light, as ratatui styles. Single source of truth for color.

use std::io::{stdin, stdout, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use ratatui::style::{Color, Modifier, Style};

pub struct Palette {
    pub green: Color,
    pub dim: Color,
    pub cyan: Color,
    pub amber: Color,
    /// Body text; dark on a light terminal.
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

/// For a light terminal. Only what was seen to read badly there differs.
/// List items swap their two grays: the title takes the second line's.
const LIGHT: Palette = Palette {
    green: Color::Rgb(30, 158, 30),
    cyan: Color::Rgb(26, 148, 150),
    white: DARK.dim,
    sub: DARK.white,
    sub_track: DARK.white,
    off: DARK.white,
    divider: Color::Rgb(222, 228, 222),
    row_bg: Color::Rgb(220, 224, 220),
    row_fg: Color::Rgb(20, 20, 20),
    row_time: Color::Rgb(70, 80, 70),
    ..DARK
};

/// The light gray second lines would vanish on a lit row's gray.
const LIGHT_LIT: Palette = Palette { sub: DARK.dim, sub_track: DARK.dim, off: DARK.dim, ..LIGHT };

static IS_LIGHT: AtomicBool = AtomicBool::new(false);

/// Set once, before the first draw.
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
/// The cursor in search results: on a light terminal, lit as a track row.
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

/// The background colour (OSC 11), then a status report: every terminal answers
/// that one, so the wait ends even where the first isn't understood.
const QUERY: &[u8] = b"\x1b]11;?\x07\x1b[5n";
const STATUS: &[u8] = b"\x1b[0n";

/// False (dark) when the terminal doesn't say. Call in raw mode, before any
/// event is read: it takes the terminal's answer from stdin itself.
pub fn terminal_is_light() -> bool {
    let mut out = stdout();
    if out.write_all(QUERY).and_then(|()| out.flush()).is_err() {
        return false;
    }
    let (tx, rx) = mpsc::channel();
    // On its own thread, as the read itself can't time out.
    std::thread::spawn(move || {
        let (mut reply, mut chunk) = (Vec::new(), [0; 64]);
        while !reply.windows(STATUS.len()).any(|w| w == STATUS) {
            match stdin().read(&mut chunk) {
                Ok(n) if n > 0 => reply.extend_from_slice(&chunk[..n]),
                _ => break,
            }
        }
        let _ = tx.send(reply);
    });
    let light = rx.recv_timeout(Duration::from_secs(1)).ok().and_then(|reply| read_background(&reply));
    tracing::info!(?light, "terminal background");
    light.unwrap_or(false)
}

/// From `ESC ] 11 ; rgb:RRRR/GGGG/BBBB`, 1 to 4 hex digits a part.
pub(super) fn read_background(reply: &[u8]) -> Option<bool> {
    let reply = std::str::from_utf8(reply).ok()?;
    let colour = reply.split_once("]11;rgb")?.1.split_once(':')?.1;
    let mut parts = colour.split(['/', '\x07', '\x1b']);
    let mut part = || {
        let hex = parts.next()?;
        let max = 16u32.checked_pow(hex.len() as u32)?.checked_sub(1)?;
        Some(f64::from(u32::from_str_radix(hex, 16).ok()?) / f64::from(max))
    };
    let (r, g, b) = (part()?, part()?, part()?);
    Some(0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5)
}
