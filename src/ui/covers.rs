//! Cover art as rows of spans: a real image in the terminals that draw Kitty's
//! (Kitty, Ghostty, Rex), else half-blocks.

use std::collections::HashMap;
use std::io::Write;

use crossterm::terminal::window_size;
use image::imageops::{self, FilterType};
use image::{DynamicImage, Rgb, RgbImage, RgbaImage};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use ratatui::widgets::Widget;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::{kitty::Kitty, Protocol};
use ratatui_image::Image;

use crate::app::model::Cover;
use crate::app::settings::CoverEra;

/// A cell showing part of an image the terminal holds, followed by marks for
/// which row and column of it.
const PLACEHOLDER: char = '\u{10EEEE}';
const MARKS: [char; 6] = ['\u{305}', '\u{30D}', '\u{30E}', '\u{310}', '\u{312}', '\u{33D}'];

/// Past this many images sent, they're sent again as they're drawn.
const SENT_MAX: usize = 1024;

#[derive(Default)]
pub struct Covers {
    /// `None`: half-blocks only.
    graphics: Option<Graphics>,
}

struct Graphics {
    /// A cell's size in pixels.
    cell: (u16, u16),
    tmux: bool,
    next_id: u32,
    sent: HashMap<(String, CoverEra, usize, usize), u32>,
}

impl Covers {
    /// What the terminal can draw, told by its name and size. It isn't asked: the
    /// answer comes on stdin, where reading it can take key presses.
    pub fn detect() -> Self {
        let var = |name| std::env::var(name).unwrap_or_default();
        let tmux = var("TERM").starts_with("tmux") || var("TERM_PROGRAM") == "tmux";
        let cell = window_size().ok().and_then(|size| {
            let cell = (size.width.checked_div(size.columns)?, size.height.checked_div(size.rows)?);
            (cell.0 > 0 && cell.1 > 0).then_some(cell)
        });
        let draws = |&cell: &(u16, u16)| {
            if tmux {
                // The library tells the outer terminal from the environment, and
                // turns tmux's passthrough on.
                Picker::from_fontsize(cell).protocol_type() == ProtocolType::Kitty
            } else {
                draws_images(&var("TERM")) || draws_images(&var("TERM_PROGRAM"))
            }
        };
        let graphics = cell.filter(draws).map(|cell| Graphics {
            cell,
            tmux,
            // An id travels as a cell colour, so 24 bits. Starting from the
            // process's own, two programs in one terminal rarely meet.
            next_id: (std::process::id() & 0xFFFF) << 8,
            sent: HashMap::new(),
        });
        tracing::info!(images = graphics.is_some(), "cover art");
        Self { graphics }
    }

    pub fn images(&self) -> bool {
        self.graphics.is_some()
    }

    /// After the screen is cleared: images are sent again as they're drawn.
    pub fn resend(&mut self) {
        if let Some(graphics) = &mut self.graphics {
            graphics.sent.clear();
        }
    }

    /// `rows` lines of `cols` cells showing `cover` as of `era`.
    pub fn lines(
        &mut self,
        url: &str,
        cover: &Cover,
        era: CoverEra,
        cols: usize,
        rows: usize,
    ) -> Vec<Vec<Span<'static>>> {
        // The first era is the half-blocks themselves, in any terminal.
        let as_image = era != CoverEra::Pixeled && cols <= MARKS.len() && rows <= MARKS.len();
        match self.graphics.as_mut().filter(|_| as_image).and_then(|g| g.id(url, cover, era, cols, rows)) {
            Some(id) => placeholders(id, cols, rows),
            None => half_blocks(cover, cols, rows),
        }
    }
}

/// By the names Kitty, Ghostty and Rex give in `TERM` or `TERM_PROGRAM`.
fn draws_images(name: &str) -> bool {
    matches!(name, "xterm-kitty" | "xterm-ghostty" | "ghostty" | "rex")
}

impl Graphics {
    /// The id the terminal holds this picture under, sending it if it doesn't.
    fn id(&mut self, url: &str, cover: &Cover, era: CoverEra, cols: usize, rows: usize) -> Option<u32> {
        let key = (url.to_string(), era, cols, rows);
        if let Some(&id) = self.sent.get(&key) {
            return Some(id);
        }
        if self.sent.len() >= SENT_MAX {
            self.sent.clear();
        }
        self.next_id = (self.next_id + 1) & 0xFF_FFFF;
        let width = cols as u32 * u32::from(self.cell.0);
        let height = rows as u32 * u32::from(self.cell.1);
        let image = picture(cover, era, width, height)?;
        let escapes = transmit(image, self.next_id, cols as u16, rows as u16, self.tmux)?;
        std::io::stdout().write_all(escapes.as_bytes()).ok()?;
        self.sent.insert(key, self.next_id);
        Some(self.next_id)
    }
}

/// The cover at the era's resolution, square and centred on a see-through
/// ground the size of its cells.
fn picture(cover: &Cover, era: CoverEra, width: u32, height: u32) -> Option<DynamicImage> {
    let (side, shown) = (u32::from(cover.side), width.min(height));
    if side == 0 || shown == 0 {
        return None;
    }
    let full = RgbImage::from_fn(side, side, |x, y| {
        let (r, g, b) = cover.pixels.get((y * side + x) as usize).copied().unwrap_or_default();
        Rgb([r, g, b])
    });
    let art = match (era == CoverEra::Semi).then_some(8) {
        Some(n) => {
            let coarse = imageops::resize(&full, n, n, FilterType::Triangle);
            imageops::resize(&coarse, shown, shown, FilterType::Nearest)
        }
        None => imageops::resize(&full, shown, shown, FilterType::CatmullRom),
    };
    let mut ground = RgbaImage::new(width, height);
    let art = DynamicImage::ImageRgb8(art).into_rgba8();
    imageops::overlay(&mut ground, &art, i64::from((width - shown) / 2), i64::from((height - shown) / 2));
    Some(DynamicImage::ImageRgba8(ground))
}

/// The escape codes that hand the terminal `image` under `id`, to be shown over
/// `cols` × `rows` placeholder cells. ratatui-image only gives them out inside
/// the cells it draws, where an overlay or a scrolled card would lose them.
fn transmit(image: DynamicImage, id: u32, cols: u16, rows: u16, tmux: bool) -> Option<String> {
    let area = Rect::new(0, 0, cols, rows);
    let mut cells = Buffer::empty(area);
    let kitty = Kitty::new(image, area, id, tmux).ok()?;
    Image::new(&Protocol::Kitty(kitty)).render(area, &mut cells);
    let (escapes, _) = cells[(0, 0)].symbol().split_once("\x1b[s")?;
    // Sized in cells too, so a font zoom scales it instead of cropping.
    Some(escapes.replacen("a=T,U=1,", &format!("a=T,U=1,c={cols},r={rows},"), 1))
}

fn placeholders(id: u32, cols: usize, rows: usize) -> Vec<Vec<Span<'static>>> {
    let [_, r, g, b] = id.to_be_bytes();
    let style = Style::default().fg(Color::Rgb(r, g, b));
    let cell = |row: usize, col: usize| Span::styled(format!("{PLACEHOLDER}{}{}", MARKS[row], MARKS[col]), style);
    (0..rows).map(|row| (0..cols).map(|col| cell(row, col)).collect()).collect()
}

/// Each cell packs two vertical pixels (fg = upper, bg = lower), sampled
/// nearest-neighbour.
fn half_blocks(cover: &Cover, cols: usize, rows: usize) -> Vec<Vec<Span<'static>>> {
    let side = cover.side as usize;
    let th = rows * 2;
    let at = |tx: usize, ty: usize| -> Color {
        let sx = (tx * side / cols).min(side.saturating_sub(1));
        let sy = (ty * side / th).min(side.saturating_sub(1));
        let (r, g, b) = cover.pixels.get(sy * side + sx).copied().unwrap_or((0, 0, 0));
        Color::Rgb(r, g, b)
    };
    (0..rows)
        .map(|row| {
            (0..cols)
                .map(|col| Span::styled("▀", Style::default().fg(at(col, row * 2)).bg(at(col, row * 2 + 1))))
                .collect()
        })
        .collect()
}
