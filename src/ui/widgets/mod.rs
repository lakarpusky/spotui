//! One part of the screen each, and what they share.

mod artist;
mod library;
mod overlays;
mod player_bar;
mod settings;
mod tracks;

pub(in crate::ui) use artist::*;
pub(in crate::ui) use library::*;
pub(in crate::ui) use overlays::*;
pub(in crate::ui) use player_bar::*;
pub(in crate::ui) use settings::*;
pub(in crate::ui) use tracks::*;

use crate::app::model::{Cover, Uri};
use crate::app::settings::CoverEra;
use crate::app::store::Listing;
use crate::ui::covers::Covers;
use crate::ui::theme;
use crate::util::cell;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

/// Album-art size shared by the queue panel and the now-playing bar.
/// Terminal cells are ~1.85–2× taller than wide, so a visual square is
/// roughly cols ≈ rows × 2. 2×6 sits flush with the 2-line song info
/// and reads as a square.
pub(in crate::ui) const COVER_ROWS: u16 = 2;

pub(in crate::ui) const COVER_COLS: u16 = 6;

/// The reusable "media row": a square cover aligned bottom-left, with its text
/// lines stacked at the bottom to its right. Used for both the queue entry and
/// the now-playing song block.
pub(in crate::ui) fn media_row(
    f: &mut Frame,
    area: Rect,
    cover: Option<(&Uri, &Cover)>,
    era: CoverEra,
    covers: &mut Covers,
    rows: &[(String, Style)],
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let ch = COVER_ROWS.min(area.height);
    let cw = if cover.is_some() { COVER_COLS.min(area.width) } else { 0 };

    if let (Some((url, cover)), true) = (cover, cw >= 2) {
        let cover_area = Rect { x: area.x, y: area.bottom() - ch, width: cw, height: ch };
        let art = covers.lines(url, cover, era, cw as usize, ch as usize);
        let lines: Vec<Line> = art.into_iter().map(Line::from).collect();
        f.render_widget(Paragraph::new(lines), cover_area);
    }

    let gap = if cw > 0 { 1 } else { 0 };
    let tx = area.x + cw + gap;
    let tw = area.right().saturating_sub(tx);
    if tw == 0 {
        return;
    }
    let pad = area.height.saturating_sub(rows.len() as u16);
    let mut lines: Vec<Line> = (0..pad).map(|_| Line::from("")).collect();
    for (s, st) in rows {
        lines.push(Line::from(Span::styled(cell(s, tw as usize), *st)));
    }
    let text_area = Rect { x: tx, y: area.y, width: tw, height: area.height };
    f.render_widget(Paragraph::new(lines), text_area);
}

pub(in crate::ui) fn pane_block(title: &str, focused: bool) -> Block<'_> {
    let style = if focused { theme::green_bold() } else { theme::cyan() };
    Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border(focused))
        .title(Span::styled(format!(" {title} "), style))
}

/// The toast that says why goes away after a while; this stays.
pub(in crate::ui) const COULDNT_LOAD: &str = "Couldn't load";

/// What to say in place of an empty list's rows.
pub(in crate::ui) fn nothing_in<T>(list: &Listing<T>, none: &'static str) -> Option<&'static str> {
    list.items.is_empty().then_some(if list.failed { COULDNT_LOAD } else { none })
}

/// Rows above the library's list.
pub(in crate::ui) const LIST_TOP: u16 = 2;

/// From this width the window shows everything: the album column, the column
/// names, the list's count and length and the progress bar.
pub(in crate::ui) const FULL_COLS: u16 = 100;
