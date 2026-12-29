//! An artist page: its title and cards.

use crate::app::model::Release;
use crate::app::nav::{ArtistPage, Pane};
use crate::app::settings::ViewMode;
use crate::app::App;
use crate::ui::theme;
use crate::ui::view::*;
use crate::ui::widgets::*;
use crate::util::{cell, scroll};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

/// Titled like a playlist: "Nas ✓ · 21 releases", with ✓ on an artist the
/// user follows.
pub(in crate::ui) fn artist_title(state: &App, page: &ArtistPage) -> String {
    let name = state.context_name(&page.uri).unwrap_or_else(|| "Artist".into());
    let mut parts = vec![if state.store.in_library(&page.uri) { format!("{name} ✓") } else { name }];
    parts.extend(
        filter_label(page.with(state.store.discography(&page.uri)))
            .or_else(|| catalog_label(state.store.release_totals.get(&page.uri))),
    );
    if !page.name_filter.is_empty() {
        parts.push(format!("“{}”", page.name_filter));
    }
    parts.extend(page.sort.map(sort_label));
    parts.join(" · ")
}

pub(in crate::ui) const CARD_TEXT_W: usize = 24;

pub(in crate::ui) const CARD_W: usize = COVER_COLS as usize + 1 + CARD_TEXT_W;

pub(in crate::ui) const CARD_GAP: usize = 3;

pub(in crate::ui) fn grid_cols(width: usize) -> usize {
    ((width + CARD_GAP) / (CARD_W + CARD_GAP)).max(1)
}

/// Reports its column count, which the reducer's up/down needs.
pub(in crate::ui) fn artist_page(f: &mut Frame, area: Rect, state: &App, page: &ArtistPage, view: &mut Viewports) {
    let page = page.with(state.store.discography(&page.uri));
    let focused = state.nav.focus == Pane::Tracks;
    let playing = state.player.track.as_ref();
    let w = area.width as usize;
    // As a list: the same cards, one per row, at full width.
    let list = state.settings.artist_view == ViewMode::List;
    let cols = if list { 1 } else { grid_cols(w) };
    view.artist_cols = cols as u16;
    let card_w = if list { w } else { CARD_W.min(w) };
    let text_w = card_w.saturating_sub(COVER_COLS as usize + 1);
    let (cover_w, cover_h) = (COVER_COLS as usize, COVER_ROWS as usize);
    let gap = " ".repeat(CARD_GAP);
    let blank_cover = Style::default().bg(theme::colors().blank);

    let shown: &[Release] = page.shown().map_or(&[], |list| &list.items);
    let loading = page.shown().is_none_or(|list| list.loading);
    let mut lines: Vec<Line> = vec![Line::from("")];
    let (mut sel_top, mut sel_bottom) = (0, 0);
    let choices = view.hits[4].get_or_insert_with(|| page.choices()).clone();
    for (row_i, row) in choices.chunks(cols).enumerate() {
        if row_i > 0 {
            lines.push(Line::from(""));
        }
        let top = lines.len();
        let mut block: Vec<Vec<Span>> = vec![Vec::new(); cover_h];
        for (c, &i) in row.iter().enumerate() {
            let r = &shown[i];
            let selected = row_i * cols + c == page.selected;
            if selected {
                (sel_top, sel_bottom) = (if row_i == 0 { 0 } else { top }, top + cover_h - 1);
            }

            let on = playing.is_some_and(|p| !r.name.is_empty() && p.album == r.name);
            // As a track row.
            let text = if focused && selected { theme::lit_row() } else { theme::white() };
            let ink = theme::on(focused && selected);
            let title_st = if on { text.fg(theme::colors().green) } else { text };
            let meta_st = text.fg(ink.sub);
            let title = if on { format!("▶ {}", r.name) } else { r.name.clone() };
            let meta = match r.year {
                Some(y) => format!("{y} · {}", release_type(r)),
                None => release_type(r).to_string(),
            };

            let art = match r.cover_url.as_ref().and_then(|u| Some((u, state.store.covers.peek(u.as_str())?))) {
                Some((url, cover)) => view.covers.lines(url, cover, state.settings.cover_era, cover_w, cover_h),
                None => vec![vec![Span::styled(" ".repeat(cover_w), blank_cover)]; cover_h],
            };
            let text = [(title, title_st), (meta, meta_st)];
            for ((line, spans), (t, st)) in block.iter_mut().zip(art).zip(text) {
                if c > 0 {
                    line.push(Span::raw(gap.clone()));
                }
                line.extend(spans);
                line.push(Span::raw(" "));
                line.push(Span::styled(cell(&t, text_w), st));
            }
        }
        lines.extend(block.into_iter().map(Line::from));
    }
    if lines.len() == 1 && !loading && !page.shown_read() {
        lines.push(Line::from(Span::styled(COULDNT_LOAD, theme::dim())));
    } else if lines.len() == 1 && !loading {
        let more = !page.fully_loaded();
        let empty = if page.name_filter.is_empty() { empty_filter_label(page.filter) } else { "No matches" };
        let text = if more { format!("{empty} in what's loaded · ↓ for more") } else { empty.to_string() };
        lines.push(Line::from(Span::styled(text, theme::dim())));
    } else if lines.len() == 1 || loading {
        if lines.len() > 1 {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled("loading…", theme::dim())));
    }

    let visible = area.height as usize;
    let mut start = scroll(&mut view.artist, sel_bottom, lines.len(), visible);
    if start > sel_top {
        start = sel_top;
        view.artist = start;
    }
    let lines: Vec<Line> = lines.into_iter().skip(start).take(visible).collect();
    f.render_widget(Paragraph::new(lines), area);
}
