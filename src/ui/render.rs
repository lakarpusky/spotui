//! Pure draw: `AppState` -> ratatui frame. No logic, no mutation. Each region
//! is its own small function so the layout stays readable.

use std::time::Duration;

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::model::{Connection, Cover, Loadable, SearchCategory};
use crate::app::state::{ArtistPage, ArtistRow, Overlay, Pane, View};
use crate::app::AppState;

use super::theme;

pub fn draw(f: &mut Frame, state: &AppState, view: &mut Viewports) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(6),    // panes
            Constraint::Length(1), // legend
        ])
        .split(f.area());

    let list_area = panes(f, rows[0], state, view);
    legend(f, rows[1], state);

    if let Overlay::Search { .. } = &state.overlay {
        search_overlay(f, rows[0], state, &mut view.search);
    }
    if let Overlay::Command { input } = &state.overlay {
        command_line(f, rows[1], input);
    }
    // Drawn last so it floats over the list and any overlay.
    if let Some(msg) = connection_notice(state).or(state.last_error.as_deref()) {
        error_toast(f, list_area, msg);
    }
}

/// Stays up until the stream is back, over any other error.
fn connection_notice(state: &AppState) -> Option<&str> {
    match &state.connection {
        Connection::Online => None,
        Connection::Reconnecting => Some("Lost the connection to Spotify. Reconnecting…"),
        Connection::Offline(why) => Some(why),
    }
}

/// Draws both panes and returns the track list's area.
fn panes(f: &mut Frame, area: Rect, state: &AppState, view: &mut Viewports) -> Rect {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(state.lib_width),
            Constraint::Min(20),
        ])
        .split(area);

    library_pane(f, cols[0], state, &mut view.library);
    tracks_pane(f, cols[1], state, view)
}

/// Album-art size shared by the queue panel and the now-playing bar.
/// Terminal cells are ~1.85–2× taller than wide, so a visual square is
/// roughly cols ≈ rows × 2. 2×6 sits flush with the 2-line song info
/// and reads as a square.
const COVER_ROWS: u16 = 2;
const COVER_COLS: u16 = 6;

/// The reusable "media row": a square cover aligned bottom-left, with its text
/// lines stacked at the bottom to its right. Used for both the queue entry and
/// the now-playing song block.
fn media_row(f: &mut Frame, area: Rect, cover: Option<&Cover>, rows: &[(String, Style)]) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let ch = COVER_ROWS.min(area.height);
    let cw = if cover.is_some() { COVER_COLS.min(area.width) } else { 0 };

    if let (Some(cover), true) = (cover, cw >= 2) {
        let cover_area = Rect { x: area.x, y: area.bottom() - ch, width: cw, height: ch };
        let lines: Vec<Line> = cover_lines(cover, cw as usize, ch as usize).into_iter().map(Line::from).collect();
        f.render_widget(Paragraph::new(lines), cover_area);
    }

    let gap = if cw > 0 { 1 } else { 0 };
    let tx = area.x + cw + gap;
    let tw = area.right().saturating_sub(tx);
    if tw == 0 {
        return;
    }
    // Bottom-align the text: blank rows above, content flush to the bottom.
    let pad = area.height.saturating_sub(rows.len() as u16);
    let mut lines: Vec<Line> = (0..pad).map(|_| Line::from("")).collect();
    for (s, st) in rows {
        lines.push(Line::from(Span::styled(cell(s, tw as usize), *st)));
    }
    let text_area = Rect { x: tx, y: area.y, width: tw, height: area.height };
    f.render_widget(Paragraph::new(lines), text_area);
}

fn pane_block(title: &str, focused: bool) -> Block<'_> {
    let style = if focused { theme::green_bold() } else { theme::cyan() };
    Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border(focused))
        .title(Span::styled(format!(" {title} "), style))
}

/// `[ Albums      Artists ]`: each bracket key beside the list it switches to.
/// Only the neighbours, since all three names don't fit the default pane width.
fn list_switcher(mode: crate::app::state::LibraryMode, width: usize) -> Line<'static> {
    let (prev, next) = (mode.step(-1).label(), mode.step(1).label());
    let gap = width.saturating_sub(prev.len() + next.len() + 4).max(1);
    Line::from(vec![
        Span::styled("[ ", theme::amber()),
        Span::styled(prev, theme::dim()),
        Span::raw(" ".repeat(gap)),
        Span::styled(next, theme::dim()),
        Span::styled(" ]", theme::amber()),
    ])
}

/// The library item the main panel belongs to: where the Esc trail started,
/// else what's on screen.
fn open_item(state: &AppState) -> Option<&str> {
    if let Some(root) = state.back.first() {
        return Some(root);
    }
    match &state.view {
        View::Artist(page) => Some(&page.uri),
        View::Tracks => state.active_context.as_deref(),
    }
}

/// The cursor while the library has the keys; otherwise the open item stays green.
fn library_row_style(focused: bool, cursor: bool, open: bool) -> Style {
    if focused && cursor {
        theme::selected()
    } else if open {
        theme::green()
    } else {
        theme::white()
    }
}

fn library_pane(f: &mut Frame, area: Rect, state: &AppState, offsets: &mut [usize; 3]) {
    use crate::app::state::LibraryMode;
    let focused = state.focus == Pane::Library;
    let title = format!("[1] {}", state.lib_mode.label().to_uppercase());
    let block = pane_block(&title, focused).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let hint = list_switcher(state.lib_mode, inner.width as usize);

    // Hint, separator, then the scrolling list — aligned with the tracks header.
    let hint_area = Rect { x: inner.x, y: inner.y, width: inner.width, height: 1 };
    let sep_area = Rect { x: inner.x, y: inner.y + 1, width: inner.width, height: 1 };
    let list_area = Rect {
        x: inner.x,
        y: inner.y + 2,
        width: inner.width,
        height: inner.height.saturating_sub(2),
    };
    let list_h = list_area.height as usize;
    f.render_widget(Paragraph::new(hint), hint_area);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled("─".repeat(inner.width as usize), theme::dim()))),
        sep_area,
    );

    let open = open_item(state);
    match state.lib_mode {
        LibraryMode::Albums => {
            let selected = state.albums.selected;
            let row_h = 3usize;
            let visible_rows = (list_h / row_h).max(1);
            let start = scroll(&mut offsets[2], selected, state.albums.items.len(), visible_rows);
            let mut lines = Vec::new();
            for (i, a) in state.albums.items.iter().enumerate().skip(start).take(visible_rows) {
                let style = library_row_style(focused, i == selected, open == Some(a.uri.as_str()));
                lines.push(Line::from(Span::styled(a.name.clone(), style)));
                let opened = state.opened_list_info(&a.uri);
                let count = a.track_count.or(opened.map(|(n, _)| n));
                let info = album_info(&a.artist, count, opened.and_then(|(_, d)| d), list_area.width as usize);
                lines.push(Line::from(Span::styled(info, theme::dim())));
                lines.push(Line::from(Span::styled("─".repeat(list_area.width as usize), theme::divider())));
            }
            if state.albums.loading { lines.push(Line::from(Span::styled("loading…", theme::dim()))); }
            f.render_widget(Paragraph::new(lines), list_area);
        }
        LibraryMode::Playlists => {
            let selected = state.playlists.selected;
            let row_h = 3usize;
            let visible_rows = (list_h / row_h).max(1);
            let start = scroll(&mut offsets[0], selected, state.playlists.items.len(), visible_rows);
            let mut lines = Vec::new();
            for (i, p) in state.playlists.items.iter().enumerate().skip(start).take(visible_rows) {
                let style = library_row_style(focused, i == selected, open == Some(p.uri.as_str()));
                lines.push(Line::from(Span::styled(p.name.clone(), style)));
                lines.push(Line::from(Span::styled(playlist_info(p, state.playlist_lengths.get(&p.uri).copied().flatten()), theme::dim())));
                lines.push(Line::from(Span::styled("─".repeat(list_area.width as usize), theme::divider())));
            }
            if state.playlists.loading { lines.push(Line::from(Span::styled("loading…", theme::dim()))); }
            f.render_widget(Paragraph::new(lines), list_area);
        }
        LibraryMode::Artists => {
            let selected = state.artists.selected;
            let row_h = 3usize;
            let visible_rows = (list_h / row_h).max(1);
            let start = scroll(&mut offsets[1], selected, state.artists.items.len(), visible_rows);
            let mut lines = Vec::new();
            for (i, a) in state.artists.items.iter().enumerate().skip(start).take(visible_rows) {
                let style = library_row_style(focused, i == selected, open == Some(a.uri.as_str()));
                let about = catalog_label(state.discographies.get(&a.uri)).unwrap_or_else(|| "Artist".into());
                lines.push(Line::from(Span::styled(a.name.clone(), style)));
                lines.push(Line::from(Span::styled(about, theme::dim())));
                lines.push(Line::from(Span::styled("─".repeat(list_area.width as usize), theme::divider())));
            }
            if state.artists.loading { lines.push(Line::from(Span::styled("loading…", theme::dim()))); }
            f.render_widget(Paragraph::new(lines), list_area);
        }
    }
}

fn tracks_pane(f: &mut Frame, area: Rect, state: &AppState, view: &mut Viewports) -> Rect {
    let focused = state.focus == Pane::Tracks;
    let title = match &state.view {
        View::Artist(_) => "[2] ARTIST".to_string(),
        View::Tracks => {
            let total = state.tracks.total.max(state.tracks.items.len() as u32);
            let dur = fmt_duration(state.tracks_duration);
            let suffix = if state.tracks.has_more() { "+" } else { "" };
            let loading = if state.tracks.loading { " · loading…" } else { "" };
            format!("[2] {} · {} tracks · {}{}{}", list_name(state), total, dur, suffix, loading)
        }
    };
    let block = pane_block(&title, focused).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);

    // Split: list above, now-playing fixed at the bottom. List height stops at the panel.
    const NP_HEIGHT: u16 = 3;
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(NP_HEIGHT)])
        .split(inner);
    let list_area = parts[0];
    let np_area = parts[1];

    match &state.view {
        View::Artist(page) => artist_page(f, list_area, state, page, &mut view.artist),
        View::Tracks => track_list(f, list_area, state, &mut view.tracks),
    }
    now_playing_bar(f, np_area, state);
    list_area
}

/// Where the list sits in the trail: "Artist › Album" when opened from an
/// artist page, otherwise "TRACKS".
fn list_name(state: &AppState) -> String {
    if state.active_context.as_deref() == Some("spotui:search") {
        return match &state.search_query {
            Some(q) => format!("SEARCH RESULTS · “{q}”"),
            None => "SEARCH RESULTS".into(),
        };
    }
    let Some(page) = state.back.last().and_then(|a| state.artist_pages.get(a)) else {
        return state.active_context.as_deref().and_then(|c| state.context_name(c)).unwrap_or_else(|| "TRACKS".into());
    };
    let artist = page.profile.as_ref().map(|p| p.name.as_str()).unwrap_or("Artist");
    let ctx = state.active_context.as_deref();
    let leaf = if ctx == Some(page.uri.as_str()) {
        "Songs"
    } else {
        page.releases.items.iter().find(|r| Some(r.uri.as_str()) == ctx).map(|r| r.name.as_str()).unwrap_or("TRACKS")
    };
    format!("{artist} › {leaf}")
}

/// The track list with its column header.
fn track_list(f: &mut Frame, list_area: Rect, state: &AppState, offset: &mut usize) {
    let focused = state.focus == Pane::Tracks;
    // Below the column header and its rule.
    let visible = list_area.height.saturating_sub(2) as usize;
    let start = scroll(offset, state.tracks.selected, state.tracks.items.len(), visible);
    let playing = state.playback.track.as_ref().map(|t| t.uri.as_str());

    let w = list_area.width as usize;
    let num_w = 4;
    let time_w = 6;
    let rest = w.saturating_sub(num_w + time_w);
    // Titles are never cut while the row can hold them: the title column grows
    // to the longest loaded title (+1 gap), and album/artist split the rest.
    let longest = state.tracks.items.iter().map(|t| t.title.width()).max().unwrap_or(0) + 1;
    let title_w = longest.clamp(rest / 3, rest);
    let album_w = (rest - title_w) / 2;
    let artist_w = rest - title_w - album_w;

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!(
            "{}{}{}{}{}",
            cell("#", num_w),
            column("TITLE", title_w),
            column("ALBUM", album_w),
            column("ARTIST", artist_w),
            rcell("TIME", time_w),
        ),
        theme::dim(),
    )));
    lines.push(Line::from(Span::styled("─".repeat(w), theme::dim())));

    for (i, t) in state.tracks.items.iter().enumerate().skip(start).take(visible) {
        let is_playing = Some(t.uri.as_str()) == playing;
        let is_sel = focused && i == state.tracks.selected;
        let style = if is_playing {
            theme::playing()
        } else if is_sel {
            theme::selected()
        } else {
            theme::white()
        };
        let num = if is_playing { "▶".to_string() } else { format!("{}", i + 1) };
        let row = format!(
            "{}{}{}{}{}",
            cell(&num, num_w),
            column(&t.title, title_w),
            column(or_placeholder(&t.album), album_w),
            column(or_placeholder(&t.artist_line()), artist_w),
            rcell(&fmt_duration(t.duration), time_w),
        );
        lines.push(Line::from(Span::styled(row, style)));
    }

    if state.tracks.loading {
        lines.push(Line::from(Span::styled("  loading more…", theme::dim())));
    }

    f.render_widget(Paragraph::new(lines), list_area);
}

/// An artist's page: a 3-line header (photo, name, genres, counts), then
/// one list of their songs and releases under section headings.
fn artist_page(f: &mut Frame, area: Rect, state: &AppState, page: &ArtistPage, offset: &mut usize) {
    const HEADER: u16 = 3;
    if area.height <= HEADER + 1 {
        return;
    }
    let profile = page.profile.as_ref();
    let name = profile.map(|p| p.name.clone()).unwrap_or_else(|| "…".into());
    let genres = profile.map(|p| p.genres.iter().take(3).cloned().collect::<Vec<_>>().join(" · ")).unwrap_or_default();
    let photo = profile.and_then(|p| p.image_url.as_deref()).and_then(|u| state.cover_cache.get(u));
    let header = Rect { height: HEADER, ..area };
    artist_header(f, header, photo, [(name, theme::green_bold()), (genres, theme::dim()), (artist_counts(state, page), theme::dim())]);

    let body = Rect { y: area.y + HEADER + 1, height: area.height - HEADER - 1, ..area };
    let focused = state.focus == Pane::Tracks;
    let playing = state.playback.track.as_ref();
    let w = body.width as usize;
    // Same # column as the track list, so songs and releases line up with it.
    // No ARTIST column: every song here is theirs.
    let (mark_w, time_w, year_w, count_w) = (4, 6, 6, 10);
    let rest = w.saturating_sub(mark_w + time_w);
    let shown = &state.tracks.items[..state.tracks.items.len().min(ArtistPage::SONGS)];
    let longest = shown.iter().map(|t| t.title.width()).max().unwrap_or(0) + 1;
    let title_w = longest.clamp(rest / 2, rest);
    let album_w = rest - title_w;
    let name_w = w.saturating_sub(mark_w + year_w + count_w);

    let mut lines: Vec<Line> = Vec::new();
    let mut sel_line = 0;
    let mut choice = 0;
    let mut song_columns = false;
    for row in page.rows(&state.tracks.items, state.tracks.total) {
        // The songs play in place, so they read as a track list: column header first.
        if matches!(row, ArtistRow::Song(_)) && !std::mem::replace(&mut song_columns, true) {
            let header = format!(
                "{}{}{}{}",
                cell("#", mark_w),
                column("TITLE", title_w),
                column("ALBUM", album_w),
                rcell("TIME", time_w),
            );
            lines.push(Line::from(Span::styled(header, theme::dim())));
        }
        let (text, is_playing) = match row {
            ArtistRow::Heading(h) => {
                if !lines.is_empty() {
                    lines.push(Line::from(""));
                }
                lines.push(Line::from(Span::styled(h, theme::cyan())));
                continue;
            }
            ArtistRow::Song(i) => {
                let t = &state.tracks.items[i];
                let on = playing.is_some_and(|p| p.uri == t.uri);
                let num = if on { "▶".to_string() } else { (i + 1).to_string() };
                let text = format!(
                    "{}{}{}{}",
                    cell(&num, mark_w),
                    column(&t.title, title_w),
                    column(or_placeholder(&t.album), album_w),
                    rcell(&fmt_duration(t.duration), time_w),
                );
                (text, on)
            }
            ArtistRow::AllSongs(n) => (format!("{}All {n} songs →", cell("", mark_w)), false),
            ArtistRow::Release(i) => {
                let r = &page.releases.items[i];
                let on = playing.is_some_and(|p| !r.name.is_empty() && p.album == r.name);
                let year = r.year.map(|y| y.to_string()).unwrap_or_default();
                let count = plural(r.track_count, "track", "tracks");
                let text = format!(
                    "{}{}{}{}",
                    cell(if on { "▶" } else { "" }, mark_w),
                    column(&r.name, name_w),
                    cell(&year, year_w),
                    rcell(&count, count_w),
                );
                (text, on)
            }
        };
        let style = if is_playing {
            theme::playing()
        } else if focused && choice == page.selected {
            theme::selected()
        } else {
            theme::white()
        };
        if choice == page.selected {
            sel_line = lines.len();
        }
        choice += 1;
        lines.push(Line::from(Span::styled(text, style)));
    }
    if lines.is_empty() || page.releases.loading {
        lines.push(Line::from(Span::styled("loading…", theme::dim())));
    }

    let visible = body.height as usize;
    let start = scroll(offset, sel_line, lines.len(), visible);
    let lines: Vec<Line> = lines.into_iter().skip(start).take(visible).collect();
    f.render_widget(Paragraph::new(lines), body);
}

/// The artist photo, with up to three text lines beside it, top-aligned.
fn artist_header(f: &mut Frame, area: Rect, photo: Option<&Cover>, rows: [(String, Style); 3]) {
    // A visual square: cells are about twice as tall as wide.
    let ph = area.height;
    let pw = if photo.is_some() { (ph * 2).min(area.width) } else { 0 };
    if let Some(photo) = photo.filter(|_| pw >= 2) {
        let lines: Vec<Line> = cover_lines(photo, pw as usize, ph as usize).into_iter().map(Line::from).collect();
        f.render_widget(Paragraph::new(lines), Rect { width: pw, ..area });
    }
    let gap = if pw > 0 { 2 } else { 0 };
    let text = Rect { x: area.x + pw + gap, width: area.width.saturating_sub(pw + gap), ..area };
    let lines: Vec<Line> =
        rows.into_iter().map(|(s, st)| Line::from(Span::styled(cell(&s, text.width as usize), st))).collect();
    f.render_widget(Paragraph::new(lines), text);
}

/// "7 albums · 14 singles · Following": whatever is known so far.
fn artist_counts(state: &AppState, page: &ArtistPage) -> String {
    // Same line as the artist's library row.
    let mut parts: Vec<String> = catalog_label(state.discographies.get(&page.uri)).into_iter().collect();
    if state.artists.items.iter().any(|a| a.uri == page.uri) {
        parts.push("Following".into());
    }
    parts.join(" · ")
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The error, word-wrapped in full, in a box floating at the bottom of `area`.
fn error_toast(f: &mut Frame, area: Rect, msg: &str) {
    let width = area.width.saturating_sub(2);
    let text_w = width.saturating_sub(4) as usize; // borders + padding
    if text_w == 0 || area.height < 3 {
        return;
    }
    let lines: Vec<Line> =
        wrap(msg, text_w).into_iter().map(|l| Line::from(Span::styled(l, theme::amber()))).collect();
    let height = (lines.len() as u16 + 2).min(area.height);
    let rect = Rect { x: area.x + 1, y: area.bottom() - height, width, height };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::amber())
        .padding(Padding::horizontal(1))
        .title(Span::styled(" ⚠ ", theme::amber()));
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines).block(block), rect);
}

/// Render a square cover as half-block rows: each cell packs two vertical
/// pixels (fg = upper, bg = lower) via nearest-neighbour sampling.
fn cover_lines(cover: &Cover, cols: usize, rows: usize) -> Vec<Vec<Span<'static>>> {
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

fn now_playing_bar(f: &mut Frame, area: Rect, state: &AppState) {
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(theme::border(false));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let track = state.playback.track.as_ref();
    let cover = track.and_then(|t| t.cover_url.as_deref()).and_then(|u| state.cover_cache.get(u));

    let (title, artist) = match track {
        Some(t) => (t.title.clone(), t.artist_line()),
        None => ("—".into(), String::new()),
    };
    let song = [(title, theme::green_bold()), (artist, theme::dim())];

    // Song info has priority: give it room and let the progress side shrink.
    // Truncation only happens inside media_row when the text exceeds the column.
    let left_w = (COVER_COLS + 1 + 40).min(inner.width.saturating_sub(20));
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(1)
        .constraints([Constraint::Length(left_w), Constraint::Min(12)])
        .split(inner);

    media_row(f, cols[0], cover, &song);

    let right = cols[1];
    let rw = right.width as usize;

    let next = state.queue.first().map(|t| t.title.as_str()).unwrap_or("—");
    let label = match (&state.playing_name, track) {
        (Some(from), Some(_)) => format!("From {from} · Next: {next}"),
        _ => format!("Next in Queue: {next}"),
    };
    let modes = play_modes(&state.playback);
    let modes_w: usize = modes.iter().map(|s| s.content.width()).sum();
    let next_label = truncate(&label, rw.saturating_sub(12 + modes_w).max(8));
    let used = next_label.chars().count() + modes_w + 3 + 8;
    let mut top = vec![Span::styled(next_label, theme::dim())];
    let vmeter = gauge(8, state.playback.volume as f64 / 100.0, '▮', '▯');
    let pad = rw.saturating_sub(used).max(1);
    top.push(Span::raw(" ".repeat(pad)));
    top.extend(modes);
    top.push(Span::styled("🔊 ", theme::green()));
    top.extend(vmeter);

    let total = state.playback.track.as_ref().map(|t| t.duration).unwrap_or_default();
    let total_s = fmt_duration(total);
    let elapsed_s = fmt_duration(state.display_progress());
    let bar_w = rw.saturating_sub(elapsed_s.len() + total_s.len() + 2).max(1);
    let mut bottom = vec![Span::styled(format!("{elapsed_s} "), theme::green())];
    bottom.extend(gauge(bar_w, progress_ratio(state), '▬', '▬'));
    bottom.push(Span::styled(format!(" {total_s}"), theme::dim()));

    // Top-align so the content sits tight under the separator.
    let lines = vec![Line::from(top), Line::from(bottom)];
    f.render_widget(Paragraph::new(lines), right);
}

/// Shuffle and repeat beside the volume: green when on, dim when off, and
/// repeat-one carries a ¹ like Spotify's icon. Text symbols rather than emoji
/// (🔀 🔁 🔂), since emoji draw in their own colours and can't be dimmed.
fn play_modes(p: &crate::app::model::Playback) -> Vec<Span<'static>> {
    use crate::app::model::RepeatMode;
    let shuffle = Span::styled("⇄", if p.shuffle { theme::green() } else { theme::dim() });
    let repeat = match p.repeat {
        RepeatMode::Off => Span::styled("↻ ", theme::dim()),
        RepeatMode::Context => Span::styled("↻ ", theme::green()),
        RepeatMode::Track => Span::styled("↻¹", theme::green()),
    };
    vec![shuffle, Span::raw(" "), repeat, Span::raw("  ")]
}

/// A key binding as it's shown everywhere: the key stands out, its description is dimmed.
fn key_hint(key: &'static str, desc: &'static str) -> [Span<'static>; 4] {
    [Span::styled(key, theme::amber()), Span::raw(" "), Span::styled(desc, theme::dim()), Span::raw("  ")]
}

fn legend(f: &mut Frame, area: Rect, state: &AppState) {
    let mut l = Vec::new();
    // Going back leads, so it's never cut off on a narrow terminal.
    if !state.back.is_empty() {
        l.extend(key_hint("Esc", "Back"));
    }
    // While the playing list isn't the one on screen.
    let playing_shown = matches!(state.view, crate::app::state::View::Tracks)
        && state.active_context.is_some()
        && state.active_context == state.playing_context;
    if state.playing_context.is_some() && !playing_shown {
        l.extend(key_hint("g", "Now playing"));
    }
    // Resize's place goes to Reconnect while offline.
    let (k7, v7) =
        if matches!(state.connection, Connection::Offline(_)) { ("R", "Reconnect") } else { ("</>", "Resize") };
    for (k, v) in [
        ("↑/↓", "Move"),
        ("⏎", "Play"),
        ("␣", "Pause"),
        ("n/p", "Skip"),
        ("s/r", "Shuffle/Repeat"),
        ("+/-", "Volume"),
        (k7, v7),
        ("/", "Search"),
        (":", "Commands"),
    ] {
        l.extend(key_hint(k, v));
    }
    f.render_widget(Paragraph::new(Line::from(l)).alignment(Alignment::Center), area);
}

fn search_overlay(f: &mut Frame, area: Rect, state: &AppState, offset: &mut usize) {
    let Overlay::Search { query, category, results, selected, total, fetched, loading_more } = &state.overlay else { return };
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border(true))
        .title(Span::styled(" SEARCH ", theme::green_bold()));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines = vec![
        Line::from(vec![
            Span::styled("/ ", theme::green_bold()),
            Span::styled(query.clone(), theme::white()),
            Span::styled("▊", theme::green()),
            Span::raw("    "),
        ]
        .into_iter()
        .chain(key_hint("Tab", category_label(*category)))
        .collect::<Vec<_>>()),
        Line::from(""),
    ];

    match results {
        Loadable::Loaded(res) if !res.is_empty() => {
            let mut header = vec![
                Span::styled(category_label(*category).to_uppercase(), theme::cyan()),
                // Repeats are dropped, so once every page is in, the true count is what's listed.
                Span::styled(
                    if fetched >= total {
                        format!("  ·  {} results  ·  ", res.len())
                    } else {
                        format!("  ·  {} of {}  ·  ", res.len(), total)
                    },
                    theme::dim(),
                ),
            ];
            for (k, v) in [("↑/↓", "Select"), ("⏎", "Open"), ("Esc", "Close")] {
                header.extend(key_hint(k, v));
            }
            lines.push(Line::from(header));
            let max = inner.height.saturating_sub(4) as usize;
            let start = scroll(offset, *selected, res.len(), max);
            let rows: Vec<(usize, String)> = match res {
                crate::app::model::SearchResults::Tracks(v) => v.iter().enumerate().map(|(i, t)| {
                    (i, format!("{} — {}", truncate(&t.title, 50), truncate(&t.artist_line(), 40)))
                }).collect(),
                crate::app::model::SearchResults::Artists(v) => v.iter().enumerate().map(|(i, a)| {
                    (i, a.name.clone())
                }).collect(),
                crate::app::model::SearchResults::Albums(v) => v.iter().enumerate().map(|(i, a)| {
                    (i, format!("{} — {}", truncate(&a.name, 40), truncate(&a.artist, 30)))
                }).collect(),
            };
            for (i, text) in rows.into_iter().skip(start).take(max) {
                let style = if i == *selected { theme::selected() } else { theme::white() };
                let marker = if i == *selected { "▶ " } else { "  " };
                lines.push(Line::from(Span::styled(format!("{marker}{text}"), style)));
            }
            if *loading_more {
                lines.push(Line::from(Span::styled("  loading more…", theme::dim())));
            }
        }
        Loadable::Loaded(_) => lines.push(Line::from(Span::styled("no results", theme::dim()))),
        Loadable::Loading => lines.push(Line::from(Span::styled("searching…", theme::dim()))),
        // The message itself is shown in full by the error toast.
        Loadable::Failed(_) => lines.push(Line::from(Span::styled("search failed", theme::amber()))),
        _ => lines.push(Line::from(Span::styled("type to search", theme::dim()))),
    }

    f.render_widget(Paragraph::new(lines), inner);
}

fn command_line(f: &mut Frame, area: Rect, input: &str) {
    f.render_widget(Clear, area);
    let line = Line::from(vec![
        Span::styled(": ", theme::green_bold()),
        Span::styled(input.to_string(), theme::white()),
        Span::styled("▊", theme::green()),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

/// Scroll positions of the on-screen lists. Display-only, so it lives in the
/// UI layer (owned by the runtime) and the core never sees it.
#[derive(Default)]
pub struct Viewports {
    /// Playlists, artists, albums.
    library: [usize; 3],
    tracks: usize,
    artist: usize,
    search: usize,
}

/// First visible row, like a normal list: it moves only when the cursor would
/// leave the view, and never scrolls past the end leaving empty rows below.
fn scroll(offset: &mut usize, selected: usize, len: usize, height: usize) -> usize {
    if height == 0 {
        return 0;
    }
    if selected < *offset {
        *offset = selected;
    } else if selected >= *offset + height {
        *offset = selected + 1 - height;
    }
    *offset = (*offset).min(len.saturating_sub(height));
    *offset
}

// --- small helpers ---

fn progress_ratio(state: &AppState) -> f64 {
    match &state.playback.track {
        Some(t) if !t.duration.is_zero() => {
            state.display_progress().as_secs_f64() / t.duration.as_secs_f64()
        }
        _ => 0.0,
    }
}

fn gauge(width: usize, ratio: f64, fill: char, empty: char) -> Vec<Span<'static>> {
    let w = width.max(1);
    let filled = ((ratio.clamp(0.0, 1.0)) * w as f64).round() as usize;
    vec![
        Span::styled(fill.to_string().repeat(filled), theme::green()),
        Span::styled(empty.to_string().repeat(w - filled), theme::dim()),
    ]
}

// Widths below are terminal columns, not chars: CJK and emoji take two.

/// Left-aligned cell: truncate (with ellipsis) or pad to exactly `w` columns.
fn cell(s: &str, w: usize) -> String {
    let t = truncate(s, w);
    let pad = w.saturating_sub(t.width());
    format!("{t}{}", " ".repeat(pad))
}

/// A table column: like `cell`, but always leaves a 1-column gap before the next.
fn column(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    format!("{} ", cell(s, w - 1))
}

/// Right-aligned cell of width `w`.
fn rcell(s: &str, w: usize) -> String {
    let t = truncate(s, w);
    format!("{}{t}", " ".repeat(w.saturating_sub(t.width())))
}

fn or_placeholder(s: &str) -> &str {
    if s.trim().is_empty() { "—" } else { s }
}

/// Word-wrap to lines of at most `w` columns; a word longer than a line is split.
fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let mut word = word.to_string();
        loop {
            let gap = usize::from(!cur.is_empty());
            if cur.width() + gap + word.width() <= w {
                if gap == 1 {
                    cur.push(' ');
                }
                cur.push_str(&word);
                break;
            }
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                continue;
            }
            let (head, tail) = split_at_width(&word, w);
            lines.push(head);
            word = tail;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Split `s` after at most `w` columns (at least one char, so wrapping progresses).
fn split_at_width(s: &str, w: usize) -> (String, String) {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        let cw = c.width().unwrap_or(0);
        if used + cw > w {
            let at = if i == 0 { c.len_utf8() } else { i };
            return (s[..at].to_string(), s[at..].to_string());
        }
        used += cw;
    }
    (s.to_string(), String::new())
}

/// "12 albums · 8 singles" once counted (and cached); genres until then.
/// "7 albums · 14 singles", or "60 releases" while only part is listed.
/// None until the artist's catalog has been seen (the row shows "Artist").
fn catalog_label(c: Option<&crate::app::state::Catalog>) -> Option<String> {
    use crate::app::state::Catalog;
    Some(match *c? {
        Catalog::Counts { albums: 0, singles: 0 } => "No releases".into(),
        Catalog::Counts { albums, singles: 0 } => plural(albums, "album", "albums"),
        Catalog::Counts { albums: 0, singles } => plural(singles, "single", "singles"),
        Catalog::Counts { albums, singles } => {
            format!("{} · {}", plural(albums, "album", "albums"), plural(singles, "single", "singles"))
        }
        Catalog::Releases(n) => plural(n, "release", "releases"),
    })
}

/// "42 tracks · 2h 41m"; the length appears once it's been worked out (and cached).
fn track_count_label(n: u32) -> String {
    match n {
        0 => "No tracks".to_string(),
        1 => "1 track".to_string(),
        n => format!("{n} tracks"),
    }
}

/// `Artist · 12 tracks · 45m`. The artist is cut to fit, so the count stays visible.
fn album_info(artist: &str, count: Option<u32>, length: Option<Duration>, width: usize) -> String {
    let Some(n) = count else { return artist.to_string() };
    let mut info = track_count_label(n);
    if let Some(d) = length.filter(|d| !d.is_zero()) {
        info = format!("{info} · {}", fmt_length(d));
    }
    let room = width.saturating_sub(info.width() + 3);
    if room < 4 {
        return info;
    }
    format!("{} · {info}", truncate(artist, room))
}

fn playlist_info(p: &crate::app::model::Playlist, length: Option<Duration>) -> String {
    let count = track_count_label(p.track_count);
    match length {
        Some(d) if !d.is_zero() => format!("{count} · {}", fmt_length(d)),
        _ => count,
    }
}

/// A long span in words-ish form: "2h 41m", "45m", "<1m".
fn fmt_length(d: Duration) -> String {
    let mins = d.as_secs() / 60;
    match (mins / 60, mins % 60) {
        (0, 0) => "<1m".into(),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m}m"),
    }
}

fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

/// Cut to at most `max` columns, ending in `…` when cut.
fn truncate(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if used + cw > max - 1 {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    out
}

fn category_label(c: SearchCategory) -> &'static str {
    match c {
        SearchCategory::Songs => "Songs",
        SearchCategory::Artists => "Artists",
        SearchCategory::Albums => "Albums",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_shows_shuffle_and_repeat() {
        use crate::app::model::RepeatMode;
        let mut s = AppState::new();
        s.playback.track = Some(track(1));
        let bar = |s: &AppState| screen(s).lines().rev().find(|l| l.contains('⇄')).unwrap_or_default().to_string();
        let off = bar(&s);
        assert!(off.contains("⇄ ↻ "), "{off}");
        s.playback.repeat = RepeatMode::Track;
        assert!(bar(&s).contains("⇄ ↻¹"), "repeat one is marked");
    }

    #[test]
    fn shuffle_and_repeat_light_up_when_on() {
        use crate::app::model::{Playback, RepeatMode};
        let lit = |p: &Playback| play_modes(p).iter().map(|s| s.style == theme::green()).collect::<Vec<_>>();
        let mut p = Playback::default();
        assert_eq!(lit(&p), [false, false, false, false]);
        p.shuffle = true;
        p.repeat = RepeatMode::Context;
        assert_eq!(lit(&p), [true, false, true, false]);
    }

    #[test]
    fn album_rows_show_the_count_beside_the_artist_and_the_length_once_opened() {
        let mins = |m: u64| Some(Duration::from_secs(m * 60));
        assert_eq!(album_info("Black Moon", Some(19), None, 40), "Black Moon · 19 tracks");
        assert_eq!(album_info("Black Moon", Some(19), mins(52), 40), "Black Moon · 19 tracks · 52m");
        assert_eq!(album_info("Black Moon", None, None, 40), "Black Moon", "no count known");
        let narrow = album_info("The Kount, Kaelin Ellis", Some(12), None, 22);
        assert!(narrow.ends_with("· 12 tracks") && narrow.width() <= 22, "{narrow}");
    }

    #[test]
    fn an_opened_album_is_known_from_the_cache() {
        let mut s = AppState::new();
        let uri = "spotify:album:a";
        s.active_context = Some(uri.into());
        s.tracks.absorb(crate::app::ports::Page { items: vec![track(1), track(2)], offset: 0, total: 2 });
        s.tracks_duration = Duration::from_secs(600);
        assert_eq!(s.opened_list_info(uri), Some((2, Some(Duration::from_secs(600)))), "on screen");
        s.track_cache.put(uri, &s.tracks, s.tracks_duration, true);
        s.active_context = Some("spotify:playlist:p".into());
        assert_eq!(s.opened_list_info(uri), Some((2, Some(Duration::from_secs(600)))), "after leaving it");
        assert_eq!(s.opened_list_info("spotify:album:never"), None);
    }

    #[test]
    fn artist_songs_read_as_a_track_list_without_an_artist_column() {
        let mut s = AppState::new();
        s.tracks.absorb(crate::app::ports::Page { items: vec![track(1), track(2)], offset: 0, total: 2 });
        s.playback.track = Some(track(2));
        s.view = View::Artist(ArtistPage::new("spotify:artist:x".into()));
        let out = screen(&s);
        let header = out.lines().find(|l| l.contains("TITLE")).expect("column header");
        assert!(header.contains('#') && header.contains("ALBUM") && header.contains("TIME"), "{header}");
        assert!(!header.contains("ARTIST"), "{header}");
        let row = |title: &str| out.lines().find(|l| l.contains(title)).unwrap().to_string();
        assert!(row("Song 1").contains("1 "), "numbered");
        assert!(row("Song 2").contains('▶'), "playing one marked");
    }

    #[test]
    fn artist_rows_say_artist_until_their_catalog_is_known() {
        use crate::app::state::Catalog;
        assert_eq!(catalog_label(None), None, "row shows the placeholder");
        assert_eq!(catalog_label(Some(&Catalog::Releases(60))).as_deref(), Some("60 releases"));
        let c = Catalog::Counts { albums: 7, singles: 14 };
        assert_eq!(catalog_label(Some(&c)).as_deref(), Some("7 albums · 14 singles"));

        let mut s = AppState::new();
        s.lib_mode = crate::app::state::LibraryMode::Artists;
        s.artists.absorb(crate::app::ports::Page {
            items: vec![crate::app::model::Artist { uri: "spotify:artist:a".into(), name: "Nas".into(), genres: vec!["rap".into()] }],
            offset: 0,
            total: 1,
        });
        assert!(screen(&s).contains("Artist"), "placeholder, not genres");
        s.discographies.put("spotify:artist:a", c);
        assert!(screen(&s).contains("7 albums · 14 singles"));
    }

    #[test]
    fn the_library_title_keeps_1_and_brackets_point_at_the_other_lists() {
        use crate::app::state::LibraryMode;
        let mut s = AppState::new();
        s.lib_mode = LibraryMode::Artists;
        let out = screen(&s);
        assert!(out.contains("[1] ARTISTS"), "{out}");
        let row = out.lines().find(|l| l.contains("[ Playlists")).expect("switcher row");
        assert!(row.contains("Albums ]"), "{row}");
    }

    fn screen(state: &AppState) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        term.draw(|f| draw(f, state, &mut Viewports::default())).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn track(n: u32) -> crate::app::model::Track {
        crate::app::model::Track {
            uri: format!("spotify:track:{n}"),
            title: format!("Song {n}"),
            artists: vec!["Band".into()],
            artist_uri: None,
            album: "Record".into(),
            cover_url: None,
            duration: std::time::Duration::from_secs(200),
        }
    }

    #[test]
    fn the_bar_says_where_the_song_plays_from_and_g_returns_to_it() {
        let mut s = AppState::new();
        s.playback.track = Some(track(1));
        s.playing_context = Some(crate::app::model::LIKED_URI.into());
        s.playing_name = Some("Liked Songs".into());
        s.active_context = Some("spotify:album:x".into());
        let out = screen(&s);
        assert!(out.contains("From Liked Songs"), "{out}");
        assert!(out.contains("g Now playing"), "{out}");

        // Back on the playing list: no hint needed.
        s.active_context = s.playing_context.clone();
        assert!(!screen(&s).contains("g Now playing"));
    }

    #[test]
    fn column_is_exact_width_with_wide_chars() {
        for s in ["short", "a much longer title than fits", "日本語のタイトルです", "🎵🎵🎵🎵🎵🎵"] {
            assert_eq!(column(s, 10).width(), 10, "{s}");
        }
    }

    #[test]
    fn wrap_keeps_every_word_within_width() {
        let msg = "Invalid limit: the search endpoint accepts at most ten results per request";
        let lines = wrap(msg, 20);
        assert!(lines.iter().all(|l| l.width() <= 20));
        assert_eq!(lines.join(" "), msg);
    }

    #[test]
    fn scroll_moves_only_at_the_edges_and_fills_to_the_bottom() {
        let mut off = 0;
        // Cursor walks the full height before the list moves.
        assert_eq!(scroll(&mut off, 9, 50, 10), 0);
        assert_eq!(scroll(&mut off, 10, 50, 10), 1);
        // Last item sits on the bottom row; no empty space below it.
        assert_eq!(scroll(&mut off, 49, 50, 10), 40);
        // Going back up keeps the view until the cursor reaches the top edge.
        assert_eq!(scroll(&mut off, 41, 50, 10), 40);
        assert_eq!(scroll(&mut off, 39, 50, 10), 39);
        // A list shorter than the panel never scrolls.
        assert_eq!(scroll(&mut off, 4, 5, 10), 0);
    }

    #[test]
    fn fmt_length_reads_naturally() {
        assert_eq!(fmt_length(Duration::from_secs(30)), "<1m");
        assert_eq!(fmt_length(Duration::from_secs(45 * 60)), "45m");
        assert_eq!(fmt_length(Duration::from_secs(9670)), "2h 41m");
    }

    #[test]
    fn search_results_list_names_its_query() {
        let mut s = AppState::new();
        s.active_context = Some("spotui:search".into());
        s.search_query = Some("bring me".into());
        assert_eq!(list_name(&s), "SEARCH RESULTS · “bring me”");
    }

    #[test]
    fn wrap_splits_words_longer_than_a_line() {
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    }
}
