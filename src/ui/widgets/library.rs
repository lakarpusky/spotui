//! The library panel.

use crate::app::model::LibraryMode;
use crate::app::nav::{Pane, Screen, Under};
use crate::app::store::Rows;
use crate::app::App;
use crate::ui::covers::Covers;
use crate::ui::theme;
use crate::ui::view::*;
use crate::ui::widgets::*;
use crate::util::{scroll, truncate};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Padding, Paragraph};
use ratatui::Frame;

/// `[Albums         Artists]`: each bracket key beside the list it switches to,
/// at its own side of the pane. Only the neighbours, since all three names
/// don't fit the default width.
pub(in crate::ui) fn list_switcher(mode: LibraryMode, width: usize) -> Line<'static> {
    let (prev, next) = (mode.step(-1).label(), mode.step(1).label());
    // Too narrow for the names: `[Alb     Art]`.
    let (prev, next) = match prev.len() + next.len() + 3 > width {
        true => (&prev[..3], &next[..3]),
        false => (prev, next),
    };
    let gap = " ".repeat(width.saturating_sub(prev.len() + next.len() + 2));
    Line::from(vec![
        Span::styled("[", theme::amber()),
        Span::styled(format!("{prev}{gap}{next}"), theme::dim()),
        Span::styled("]", theme::amber()),
    ])
}

/// The library item the main panel belongs to: where the Esc trail started,
/// else what's on screen.
pub(in crate::ui) fn open_item(state: &App) -> Option<&str> {
    if let Some(root) = state.nav.back.first() {
        return Some(root);
    }
    match &state.nav.screen {
        Screen::Artist(page) => Some(&page.uri),
        Screen::Settings { under: Under::Artist(uri), .. } => Some(uri),
        Screen::Tracks(_) | Screen::Settings { .. } => state.nav.list(),
    }
}

/// The cursor while the library has the keys; otherwise the open item stays green.
pub(in crate::ui) fn library_row_style(focused: bool, cursor: bool, open: bool) -> Style {
    if focused && cursor {
        theme::selected()
    } else if open {
        theme::green()
    } else {
        theme::white()
    }
}

/// Given `player`, it's the only pane, so the player bar and the keys hint go
/// in it. Returns the area above the bar.
pub(in crate::ui) fn library_pane(
    f: &mut Frame,
    area: Rect,
    state: &App,
    offsets: &mut [usize; 3],
    hits: &mut [Option<Vec<usize>>],
    player: Option<&mut Covers>,
) -> Rect {
    let focused = state.nav.focus == Pane::Library;
    let filter = state.nav.lib_filter();
    let mut title = format!("[1] {}", state.nav.lib_mode.label().to_uppercase());
    if !filter.is_empty() {
        title.push_str(&format!(" · “{filter}”"));
    }
    let mut block = pane_block(&title, focused).padding(Padding::horizontal(1));
    if player.is_some() {
        block = block.title_bottom(keys_hint().right_aligned());
    }
    let mut inner = block.inner(area);
    f.render_widget(block, area);
    let above = inner;
    if let Some(covers) = player {
        let parts = with_player(inner);
        inner = parts[0];
        now_playing_bar(f, parts[1], state, covers);
    }
    let above = Rect { height: inner.height, ..above };
    let hint = list_switcher(state.nav.lib_mode, inner.width as usize);

    // Hint, separator, then the scrolling list, level with the tracks' where
    // they have column names. A very low terminal has no room for them all.
    let hint_area = Rect { height: 1, ..inner }.intersection(inner);
    let sep_area = Rect { y: inner.y + 1, height: 1, ..inner }.intersection(inner);
    let list_area =
        Rect { y: inner.y + LIST_TOP, height: inner.height.saturating_sub(LIST_TOP), ..inner }.intersection(inner);
    let list_h = list_area.height as usize;
    f.render_widget(Paragraph::new(hint), hint_area);
    f.render_widget(Paragraph::new(Line::from(Span::styled("─".repeat(inner.width as usize), theme::dim()))), sep_area);

    let open = open_item(state);
    let row_h = 3usize;
    let loading = match state.nav.lib_mode {
        LibraryMode::Albums => state.store.albums.loading,
        LibraryMode::Playlists => state.store.playlists.loading,
        LibraryMode::Artists => state.store.artists.loading,
    };
    // Rows that show whole (the last needs no divider), keeping a line for
    // "loading…". The next one is drawn too, so no gap is left at the bottom.
    let visible_rows = ((list_h + 1 - usize::from(loading)) / row_h).max(1);
    let divider = || Line::from(Span::styled("─".repeat(list_area.width as usize), theme::divider()));
    let fit = |text: &str| truncate(text, list_area.width as usize);
    // The rows the filter keeps, and where the cursor sits among them.
    fn rows<T: crate::app::filter::Named>(
        list: Rows<'_, T>,
        filter: &str,
        offset: &mut usize,
        visible: usize,
        kept: &mut Option<Vec<usize>>,
    ) -> Vec<(usize, bool)> {
        let hits = kept.get_or_insert_with(|| list.matching(filter));
        let at = hits.iter().position(|&i| i == list.selected).unwrap_or(0);
        let start = scroll(offset, at, hits.len(), visible);
        hits.iter().skip(start).take(visible + 1).map(|&i| (i, i == list.selected)).collect()
    }
    let mut lines = Vec::new();
    let (has_more, empty) = match state.nav.lib_mode {
        LibraryMode::Albums => {
            for (i, sel) in rows(state.albums(), filter, &mut offsets[2], visible_rows, &mut hits[2]) {
                let a = &state.store.albums.items[i];
                let style = library_row_style(focused, sel, open == Some(a.uri.as_str()));
                lines.push(Line::from(Span::styled(fit(&a.name), style)));
                let opened = state.opened_list_info(&a.uri);
                let count = a.track_count.or(opened.map(|(n, _)| n));
                let info = album_info(&a.artist, count, opened.and_then(|(_, d)| d), list_area.width as usize);
                lines.push(Line::from(Span::styled(info, Style::default().fg(theme::colors().sub))));
                lines.push(divider());
            }
            (state.store.albums.has_more(), nothing_in(&state.store.albums, "No saved albums"))
        }
        LibraryMode::Playlists => {
            for (i, sel) in rows(state.playlists(), filter, &mut offsets[0], visible_rows, &mut hits[0]) {
                let p = &state.store.playlists.items[i];
                let style = library_row_style(focused, sel, open == Some(p.uri.as_str()));
                lines.push(Line::from(Span::styled(fit(&p.name), style)));
                let info = playlist_info(p, state.store.playlist_lengths.get(&p.uri).copied().flatten());
                lines.push(Line::from(Span::styled(fit(&info), Style::default().fg(theme::colors().sub))));
                lines.push(divider());
            }
            (state.store.playlists.has_more(), nothing_in(&state.store.playlists, "No playlists"))
        }
        LibraryMode::Artists => {
            for (i, sel) in rows(state.artists(), filter, &mut offsets[1], visible_rows, &mut hits[1]) {
                let a = &state.store.artists.items[i];
                let style = library_row_style(focused, sel, open == Some(a.uri.as_str()));
                let about = catalog_label(state.store.release_totals.get(&a.uri)).unwrap_or_else(|| "Artist".into());
                lines.push(Line::from(Span::styled(fit(&a.name), style)));
                lines.push(Line::from(Span::styled(fit(&about), Style::default().fg(theme::colors().sub))));
                lines.push(divider());
            }
            (state.store.artists.has_more(), nothing_in(&state.store.artists, "No followed artists"))
        }
    };
    if loading {
        lines.push(Line::from(Span::styled("loading…", theme::dim())));
    } else if let Some(text) = empty {
        lines.push(Line::from(Span::styled(text, theme::dim())));
    } else if lines.is_empty() && !filter.is_empty() {
        lines.push(Line::from(Span::styled(if has_more { "No matches loaded" } else { "No matches" }, theme::dim())));
        if has_more {
            lines.push(Line::from(Span::styled("↓ for more", theme::dim())));
        }
    }
    f.render_widget(Paragraph::new(lines), list_area);
    above
}
