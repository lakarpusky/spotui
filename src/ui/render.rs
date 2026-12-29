//! Pure draw: no logic, no mutation.

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::app::model::{Connection, Cover, Loadable, Release, RepeatMode, SearchCategory, SearchResults, Uri};
use crate::app::nav::{ArtistPage, LibraryMode, Overlay, Pane, Screen, Under};
use crate::app::ports::PortError;
use crate::app::settings::{fit_width, library_max, CoverEra, Row, ViewMode, TWO_PANES};
use crate::app::state::WebLogin;
use crate::app::store::Search;
use crate::app::store::{Listing, Rows};
use crate::app::AppState;

use super::covers::Covers;
use super::labels::{
    album_info, catalog_label, empty_filter_label, filter_label, list_name, play_modes, playlist_info, release_type,
    sort_label,
};
use super::text::{cell, column, fmt_duration, or_placeholder, rcell, scroll, truncate, truncate_start, wrap};

use super::theme;

pub fn draw(f: &mut Frame, state: &AppState, view: &mut Viewports) {
    let area = f.area();
    let list_area = panes(f, area, state, view);

    match &state.nav.overlay {
        Overlay::Search { .. } => search_overlay(f, area, state, &mut view.search),
        // Over the bottom border, so it takes no row of its own.
        Overlay::Command { input } => {
            command_line(f, Rect { y: area.bottom().saturating_sub(1), height: 1.min(area.height), ..area }, input)
        }
        Overlay::None if state.nav.keys_open => key_panel(f, list_area, state),
        Overlay::None => {}
    }
    // Drawn last so it floats over the list and any overlay.
    if let Some((_, prompt)) = &state.nav.confirm {
        // Over anything else: Enter mustn't confirm what isn't on screen.
        toast(f, list_area, "⚠", prompt, theme::amber());
    } else if let Some(msg) =
        connection_notice(state).or_else(|| state.last_error.clone()).or_else(|| login_notice(state))
    {
        toast(f, list_area, "⚠", &msg, theme::amber());
    } else if let Some((icon, msg)) = &state.notice {
        toast(f, list_area, icon, msg, theme::green());
    } else if let Some((_, msg)) = state.retrying.last() {
        toast(f, list_area, "⚠", msg, theme::amber());
    }
}

/// Stays up until the stream is back, over any other error.
fn connection_notice(state: &AppState) -> Option<String> {
    let wait = state.reconnect_wait().map(|left| left.as_secs() + 1);
    Some(match (&state.connection, wait) {
        (Connection::Online | Connection::Connecting, _) => return None,
        (Connection::NoSound, _) => "The sound output stopped working, so songs can't play. Restart spotui.".into(),
        (Connection::Reconnecting, _) => "Lost the connection to Spotify. Reconnecting…".into(),
        (Connection::LoggingIn, Some(_)) => "Log in to Spotify in your browser.".into(),
        (Connection::LoggingIn, None) => {
            "Log in to Spotify in your browser. If you closed the page, press R to open it again.".into()
        }
        (Connection::Offline(why), Some(secs)) => format!("{why} You can press R again in {secs}s."),
        (Connection::Offline(why), None) => why.clone(),
    })
}

/// Stays up like the stream's, but under any error, which says more.
fn login_notice(state: &AppState) -> Option<String> {
    let wait = state.reconnect_wait().map(|left| left.as_secs() + 1);
    Some(match (state.web_login, wait) {
        (WebLogin::Good, _) => return None,
        (WebLogin::ClientRefused, _) => PortError::ClientRefused.to_string(),
        (WebLogin::Expired, None) => "Spotify login expired. Press R to log in again.".into(),
        (WebLogin::Expired, Some(secs)) => format!("Spotify login expired. You can press R again in {secs}s."),
        (WebLogin::InBrowser, Some(_)) => "Log in to Spotify in your browser.".into(),
        (WebLogin::InBrowser, None) => {
            "Log in to Spotify in your browser. If you closed the page, press R to open it again.".into()
        }
    })
}

/// Draws both panes and returns the track list's area.
fn panes(f: &mut Frame, area: Rect, state: &AppState, view: &mut Viewports) -> Rect {
    view.one_pane = area.width < TWO_PANES;
    // With one pane nothing limits the saved width, so settings shows it.
    view.library_max = if view.one_pane { fit_width(i32::MAX) } else { library_max(area.width) };
    if view.one_pane {
        return match state.nav.focus {
            Pane::Library => library_pane(f, area, state, &mut view.library, &mut view.hits, Some(&mut view.covers)),
            Pane::Tracks => tracks_pane(f, area, state, view),
        };
    }
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(state.settings.lib_width.min(view.library_max)), Constraint::Min(20)])
        .split(area);

    library_pane(f, cols[0], state, &mut view.library, &mut view.hits, None);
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
fn media_row(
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

/// Nothing playing: the cover and its two lines of text as blank shapes, so
/// the corner isn't empty.
fn no_song(f: &mut Frame, area: Rect) {
    let text_w = usize::from(area.width.saturating_sub(COVER_COLS + 1));
    let line = |bar: usize| {
        Line::from(vec![
            Span::styled(" ".repeat(usize::from(COVER_COLS)), Style::default().bg(theme::colors().row_bg)),
            Span::raw(" "),
            Span::styled("▬".repeat(bar.min(text_w)), Style::default().fg(theme::colors().faint)),
        ])
    };
    f.render_widget(Paragraph::new(vec![line(NO_SONG_W), line(10)]), area);
}

fn pane_block(title: &str, focused: bool) -> Block<'_> {
    let style = if focused { theme::green_bold() } else { theme::cyan() };
    Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border(focused))
        .title(Span::styled(format!(" {title} "), style))
}

/// `[Albums         Artists]`: each bracket key beside the list it switches to,
/// at its own side of the pane. Only the neighbours, since all three names
/// don't fit the default width.
fn list_switcher(mode: LibraryMode, width: usize) -> Line<'static> {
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
fn open_item(state: &AppState) -> Option<&str> {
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
fn library_row_style(focused: bool, cursor: bool, open: bool) -> Style {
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
fn library_pane(
    f: &mut Frame,
    area: Rect,
    state: &AppState,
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
    fn rows<T: crate::app::nav::filter::Named>(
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

fn keys_hint() -> Line<'static> {
    Line::from(vec![Span::raw(" "), Span::styled("?", theme::amber()), Span::styled(" Keys ", theme::dim())])
}

/// A pane's inside: what it lists, and the now-playing bar fixed at the bottom.
/// The list stops at the panel.
fn with_player(inner: Rect) -> std::rc::Rc<[Rect]> {
    const NP_HEIGHT: u16 = 3;
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(NP_HEIGHT)])
        .split(inner)
}

/// The toast that says why goes away after a while; this stays.
const COULDNT_LOAD: &str = "Couldn't load";

/// What to say in place of an empty list's rows.
fn nothing_in<T>(list: &Listing<T>, none: &'static str) -> Option<&'static str> {
    list.items.is_empty().then_some(if list.failed { COULDNT_LOAD } else { none })
}

fn tracks_pane(f: &mut Frame, area: Rect, state: &AppState, view: &mut Viewports) -> Rect {
    let focused = state.nav.focus == Pane::Tracks;
    let title = match &state.nav.screen {
        Screen::Artist(page) => format!("[2] {}", artist_title(state, page)),
        Screen::Settings { .. } => "[2] SETTINGS".into(),
        Screen::Tracks(_) => {
            let songs = state.songs();
            let total = songs.total.max(songs.items.len() as u32);
            let loading = if songs.loading { " · loading…" } else { "" };
            let mut filter = if state.nav.list_filter().is_empty() {
                String::new()
            } else {
                format!(" · “{}”", state.nav.list_filter())
            };
            if let Some(sort) = state.track_cursor().sort {
                filter.push_str(&format!(" · {}", sort_label(sort)));
            }
            // The count and length are in the library's rows too, so only a
            // full-width window repeats them. Short of room the
            // length goes, then the count, rather than be cut mid-number.
            let spare = f.area().width >= FULL_COLS;
            let dur = fmt_duration(songs.length());
            let suffix = if songs.has_more() { "+" } else { "" };
            let name = format!("[2] {}", list_name(state));
            let counted = format!("{name} · {total} tracks");
            let timed = format!("{counted} · {dur}{suffix}");
            let room = usize::from(area.width.saturating_sub(4)).saturating_sub(filter.width() + loading.width());
            let shown = [timed, counted].into_iter().find(|title| spare && title.width() <= room).unwrap_or(name);
            format!("{shown}{filter}{loading}")
        }
    };
    let block = pane_block(&title, focused).padding(Padding::horizontal(1)).title_bottom(keys_hint().right_aligned());
    let inner = block.inner(area);
    f.render_widget(block, area);

    let parts = with_player(inner);
    let list_area = parts[0];
    let np_area = parts[1];

    match &state.nav.screen {
        Screen::Artist(page) => artist_page(f, list_area, state, page, view),
        Screen::Tracks(_) => track_list(f, list_area, state, &mut view.tracks, &mut view.hits[3]),
        Screen::Settings { selected, .. } => settings_page(f, list_area, state, *selected, view.covers.images()),
    }
    now_playing_bar(f, np_area, state, &mut view.covers);
    list_area
}

/// Settings in groups, a line each: the name with every choice (the current one
/// green). The cursor lights its texts, without a ground. Below, what the
/// picked option is for.
fn settings_page(f: &mut Frame, area: Rect, state: &AppState, picked: usize, images: bool) {
    const NAME_W: usize = 17;
    let choice = |text: &'static str, on: bool| Span::styled(text, if on { theme::green() } else { theme::dim() });
    let dot = || Span::styled(" · ", theme::dim());
    let switch = |on: bool| vec![choice("off", !on), dot(), choice("on", on)];
    // As a list item's second line.
    let heading = |text: &'static str| Line::from(Span::styled(text, Style::default().fg(theme::colors().sub)));
    let width = area.width as usize;
    let mut lines = Vec::new();
    let mut cursor_line = 0;
    for (i, row) in Row::ALL.iter().enumerate() {
        let group = match row {
            Row::Shuffle => Some("PLAYBACK"),
            Row::LibraryWidth => Some("LAYOUT"),
            Row::AlbumColumn => Some("COLUMNS"),
            Row::CoverEra => Some("IMAGES"),
            _ => None,
        };
        if let Some(group) = group {
            // No gap above the first: the pane's title is there.
            if !lines.is_empty() {
                lines.push(Line::from(""));
            }
            lines.push(heading(group));
            lines.push(Line::from(Span::styled("─".repeat(width), theme::divider())));
        }
        let (name, value) = match row {
            Row::Shuffle => {
                let on = state.player.shuffle;
                ("Shuffle", switch(on))
            }
            Row::Repeat => {
                let is = |mode| state.player.repeat == mode;
                let modes = vec![
                    choice("off", is(RepeatMode::Off)),
                    dot(),
                    choice("list", is(RepeatMode::Context)),
                    dot(),
                    choice("song", is(RepeatMode::Track)),
                ];
                ("Repeat", modes)
            }
            Row::LibraryWidth => {
                let width = Span::styled(state.library_width().to_string(), theme::green());
                ("Library", vec![Span::styled("‹ ", theme::dim()), width, Span::styled(" ›", theme::dim())])
            }
            Row::TrackView => {
                let is = |view| state.settings.track_view == view;
                let views = vec![choice("list", is(ViewMode::List)), dot(), choice("compact", is(ViewMode::Compact))];
                ("Songs", views)
            }
            Row::ArtistView => {
                let is = |view| state.settings.artist_view == view;
                let views = vec![choice("grid", is(ViewMode::Grid)), dot(), choice("list", is(ViewMode::List))];
                ("Releases", views)
            }
            Row::AlbumColumn => ("Album", switch(state.settings.album_column)),
            Row::TimeColumn => ("Time", switch(state.settings.time_column)),
            Row::CoverEra => {
                let is = |era| state.settings.cover_era == era;
                let eras = vec![
                    choice("1985", is(CoverEra::Pixeled)),
                    dot(),
                    choice("1995", is(CoverEra::Semi)),
                    dot(),
                    choice("Today", is(CoverEra::Clear)),
                ];
                ("Covers", eras)
            }
        };
        let cursor = state.nav.focus == Pane::Tracks && i == picked;
        let text = if cursor { theme::white().fg(theme::colors().row_fg) } else { theme::white() };
        let mut spans = vec![Span::styled(cell(name, NAME_W), text)];
        let mut value = value;
        // Too narrow for every choice: the current one, in green, alone.
        if value.iter().chain(&spans).map(|span| span.width()).sum::<usize>() > width {
            value.retain(|span| span.style.fg == Some(theme::colors().green));
        }
        if cursor {
            // As a track row's time: the dim parts come up with the name.
            for span in value.iter_mut().filter(|span| span.style.fg == Some(theme::colors().dim)) {
                span.style = span.style.fg(theme::colors().row_time);
            }
            cursor_line = lines.len();
        }
        spans.extend(value);
        lines.push(Line::from(spans));
    }
    let about = match Row::ALL[picked] {
        Row::Shuffle => "Play songs in random order",
        Row::Repeat => "Play a song or a list again when it ends",
        Row::LibraryWidth => "How wide the left panel is",
        Row::TrackView => "How songs are laid out in track lists",
        Row::ArtistView => "How an artist's albums are laid out",
        Row::AlbumColumn => "Each song's album name, in wide windows",
        Row::TimeColumn => "How long each song is",
        Row::CoverEra if !images => "This terminal can't show images, only blocks",
        Row::CoverEra => "The look of cover art, from retro to sharp",
    };
    let foot = vec![
        Line::from(""),
        Line::from(Span::styled(truncate(about, width), Style::default().fg(theme::colors().faint))),
        Line::from(Span::styled("↑↓ pick · ←→ change · Esc close", theme::dim())),
    ];
    // The foot follows the options; a short screen keeps it at the bottom and
    // scrolls them to keep the cursor's row on it.
    let body = (lines.len() as u16).min(area.height.saturating_sub(foot.len() as u16)).max(area.height.min(1));
    let scrolled = (cursor_line + 1).saturating_sub(body as usize) as u16;
    f.render_widget(Paragraph::new(lines).scroll((scrolled, 0)), Rect { height: body, ..area });
    f.render_widget(Paragraph::new(foot), Rect { y: area.y + body, height: area.height - body, ..area });
}

/// The track list, with its column names in a full-width window.
fn track_list(f: &mut Frame, list_area: Rect, state: &AppState, offset: &mut usize, kept: &mut Option<Vec<usize>>) {
    let focused = state.nav.focus == Pane::Tracks;
    let with_artist = state.settings.track_view != ViewMode::Compact;
    let row_h = if with_artist { 2 } else { 1 };
    // The names and their rule: in a smaller window both go,
    // and the songs take their rows.
    let head: u16 = if f.area().width >= FULL_COLS { 2 } else { 0 };
    let visible = (list_area.height.saturating_sub(head) as usize / row_h).max(1);
    let filter = state.nav.list_filter();
    let songs = state.songs();
    let selected = state.track_cursor().selected;
    let hits = kept.get_or_insert_with(|| state.rows().matching(filter));
    let at = hits.iter().position(|&i| i == selected).unwrap_or(0);
    let start = scroll(offset, at, hits.len(), visible);
    let playing = state.player.track.as_ref().map(|t| t.uri.as_str());

    let w = list_area.width as usize;
    let num_w = 4;
    let time_w = if state.settings.time_column { 6 } else { 0 };
    let rest = w.saturating_sub(num_w + time_w);
    // Even columns; the title takes what doesn't divide, and a hidden one's room.
    // In a small window the title takes the album's room too.
    let album_w = if state.settings.album_column && f.area().width >= FULL_COLS { rest / 2 } else { 0 };
    let title_w = rest - album_w;
    let timed = |text: &str| if state.settings.time_column { rcell(text, time_w) } else { String::new() };

    let mut lines: Vec<Line> = Vec::new();
    if head > 0 {
        lines.push(Line::from(Span::styled(
            format!("{}{}{}{}", cell("#", num_w), column("TITLE", title_w), column("ALBUM", album_w), timed("TIME"),),
            theme::dim(),
        )));
        lines.push(Line::from(Span::styled("─".repeat(w), theme::dim())));
    }

    // Numbered as shown: filtered, 1..n over the matches.
    for (n, &i) in hits.iter().enumerate().skip(start).take(visible) {
        let t = &songs.items[i];
        let is_playing = Some(t.uri.as_str()) == playing;
        let is_sel = focused && i == selected;
        // The cursor's row lights up. The current song has a green title, and its
        // number turns into ▶ while it sounds.
        let text = if is_sel { theme::lit_row() } else { theme::white() };
        let ink = theme::on(is_sel);
        let text = if t.playable { text } else { text.fg(ink.off) };
        let title_style = if is_playing { text.fg(theme::colors().green) } else { text };
        let sounding = is_playing && state.player.is_playing();
        let num = if sounding || (is_sel && t.playable) { "▶".to_string() } else { format!("{}", n + 1) };
        let num_style = match (is_sel, is_playing) {
            (true, _) => text,
            (false, true) => theme::green(),
            (false, false) => theme::dim(),
        };
        let time_style = match (t.playable, is_sel) {
            (true, true) => text.fg(ink.row_time),
            (true, false) => text.patch(theme::dim()),
            (false, _) => text,
        };
        lines.push(Line::from(vec![
            Span::styled(cell(&num, num_w), num_style),
            Span::styled(column(&t.title, title_w), title_style),
            Span::styled(column(or_placeholder(&t.album), album_w), text),
            Span::styled(timed(&fmt_duration(t.duration)), time_style),
        ]));
        if with_artist {
            // Dimmed on every row; only the cursor's ground shows under it.
            let artist_style = text.fg(ink.sub_track);
            // Padded to the end, so a highlight covers both lines alike.
            let artist = cell(&column(or_placeholder(&t.artist_line()), title_w), w.saturating_sub(num_w));
            lines.push(Line::from(vec![Span::styled(cell("", num_w), num_style), Span::styled(artist, artist_style)]));
        }
    }

    if songs.loading {
        let text = if songs.items.is_empty() { "loading…" } else { "  loading more…" };
        lines.push(Line::from(Span::styled(text, theme::dim())));
    } else if let Some(text) = nothing_in(songs, "No songs yet") {
        lines.push(Line::from(Span::styled(text, theme::dim())));
    } else if hits.is_empty() {
        let text = if songs.has_more() { "No matches in what's loaded · ↓ for more" } else { "No matches" };
        lines.push(Line::from(Span::styled(text, theme::dim())));
    }

    f.render_widget(Paragraph::new(lines), list_area);
}

/// Titled like a playlist: "Nas ✓ · 21 releases", with ✓ on an artist the
/// user follows.
fn artist_title(state: &AppState, page: &ArtistPage) -> String {
    let name = state.context_name(&page.uri).unwrap_or_else(|| "Artist".into());
    let mut parts = vec![if state.in_library(&page.uri) { format!("{name} ✓") } else { name }];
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

const CARD_TEXT_W: usize = 24;
const CARD_W: usize = COVER_COLS as usize + 1 + CARD_TEXT_W;
const CARD_GAP: usize = 3;

fn grid_cols(width: usize) -> usize {
    ((width + CARD_GAP) / (CARD_W + CARD_GAP)).max(1)
}

/// Reports its column count, which the reducer's up/down needs.
fn artist_page(f: &mut Frame, area: Rect, state: &AppState, page: &ArtistPage, view: &mut Viewports) {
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

            let art = match r.cover_url.as_ref().and_then(|u| Some((u, state.store.covers.peek(u)?))) {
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

/// A message floating at the bottom of `area`, no frame: "icon text", the
/// wrapped lines lined up under the text.
fn toast(f: &mut Frame, area: Rect, icon: &str, msg: &str, style: Style) {
    let width = area.width.saturating_sub(2);
    let text_w = width.saturating_sub(2) as usize; // the icon and its space
    if text_w == 0 || area.height == 0 {
        return;
    }
    let lines: Vec<Line> = wrap(msg, text_w)
        .into_iter()
        .enumerate()
        .map(|(i, l)| Line::from(Span::styled(if i == 0 { format!("{icon} {l}") } else { format!("  {l}") }, style)))
        .collect();
    let height = (lines.len() as u16).min(area.height);
    let rect = Rect { x: area.x + 1, y: area.bottom() - height, width, height };
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines), rect);
}

fn now_playing_bar(f: &mut Frame, area: Rect, state: &AppState, covers: &mut Covers) {
    let block = Block::default().borders(Borders::TOP).border_style(theme::border(false));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let track = state.player.track.as_ref();
    let cover = track.and_then(|t| t.cover_url.as_ref()).and_then(|u| Some((u, state.store.covers.peek(u)?)));

    let (title, artist) = track.map(|t| (t.title.clone(), t.artist_line())).unwrap_or_default();
    let song = [(title, theme::green_bold()), (artist, theme::dim())];

    // A smaller window shows "0:00/0:00" instead of the progress bar, and the
    // song gets up to 40 columns, never less than half. With the bar, the song
    // takes what its text needs, half the width at most, and the bar runs from
    // there to the right edge.
    let compact = f.area().width < FULL_COLS;
    let left_w = if compact {
        (COVER_COLS + 1 + 40).min(inner.width.saturating_sub(TIMES_W)).max(inner.width / 2)
    } else {
        let text = match track {
            Some(_) => song.iter().map(|(line, _)| line.width()).max().unwrap_or(0),
            None => NO_SONG_W,
        };
        let need = usize::from(COVER_COLS + 1 + SONG_GAP).saturating_add(text);
        u16::try_from(need).unwrap_or(u16::MAX).min(inner.width / 2)
    };
    let total = track.map(|t| t.duration).unwrap_or_default();
    let total_s = fmt_duration(total);
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(1)
        .constraints([Constraint::Length(left_w), Constraint::Min(12)])
        .split(inner);

    if track.is_some() {
        media_row(f, cols[0], cover, state.settings.cover_era, covers, &song);
    } else {
        no_song(f, cols[0]);
    }

    let right = cols[1];
    let rw = right.width as usize;

    let next = state.player.upcoming.first().map(|t| t.title.as_str()).unwrap_or("—");
    let from = state.player.name.as_deref().filter(|_| track.is_some());
    let modes = play_modes(&state.player);
    // Shuffle and repeat end where the progress bar does, and the volume sits at
    // the edge, over the total time, with room for "100%" and a gap, so they
    // never move or crowd each other. Narrow: "up next" goes first, then the
    // volume, rather than either being cut.
    let width = |spans: &[Span]| spans.iter().map(|s| s.content.width()).sum::<usize>();
    let level = format!("{}%", state.player.volume);
    let tail = (total_s.len() + 1).max(VOLUME_W);
    let gap = tail.saturating_sub(level.len());
    let volume = [Span::raw(" ".repeat(gap)), Span::styled(level, theme::green())];
    let mut controls = modes;
    if width(&controls) + width(&volume) <= rw {
        controls.extend(volume);
    }
    let right_w = width(&controls);
    let room = rw.saturating_sub(1 + right_w);
    // Only once there's a song to come after.
    let mut top = if track.is_some() && room >= UP_NEXT_MIN { up_next(from, next, room) } else { vec![] };
    let pad = rw.saturating_sub(width(&top) + right_w);
    top.push(Span::raw(" ".repeat(pad)));
    top.extend(controls);

    let elapsed_s = fmt_duration(state.player.display_progress());
    let bottom = if compact {
        let pad = rw.saturating_sub(elapsed_s.len() + 1 + total_s.len());
        vec![
            Span::raw(" ".repeat(pad)),
            Span::styled(elapsed_s, theme::green()),
            Span::styled(format!("/{total_s}"), theme::dim()),
        ]
    } else {
        let bar_w = rw.saturating_sub(elapsed_s.len() + 1 + tail);
        let mut spans = vec![Span::styled(format!("{elapsed_s} "), theme::green())];
        spans.extend(gauge(bar_w, progress_ratio(state), '▬', '▬'));
        spans.push(Span::styled(format!("{total_s:>tail$}"), theme::dim()));
        spans
    };

    // Top-align so the content sits tight under the separator.
    let lines = vec![Line::from(top), Line::from(bottom)];
    f.render_widget(Paragraph::new(lines), right);
}

/// Rows above the library's list.
const LIST_TOP: u16 = 2;
/// From this width the window shows everything: the album column, the column
/// names, the list's count and length and the progress bar.
const FULL_COLS: u16 = 100;
/// What the player keeps beside the song for the two times, with no progress bar.
const TIMES_W: u16 = 16;
/// "100%" and the gap before it.
const VOLUME_W: usize = 6;
/// Extra space between the song's text and the progress bar.
const SONG_GAP: u16 = 5;
/// The longer of the two bars shown with nothing playing.
const NO_SONG_W: usize = 16;
/// Less room than this says nothing readable about what's next.
const UP_NEXT_MIN: usize = 16;

/// "List ▸ Next song", dimmed: the playing list and the song after this one.
/// The list is named only when both fit whole.
fn up_next(from: Option<&str>, next: &str, budget: usize) -> Vec<Span<'static>> {
    const SEP: &str = " ▸ ";
    let Some(from) = from.filter(|from| from.width() + SEP.width() + next.width() <= budget) else {
        return vec![
            Span::styled("▸ ", theme::dim()),
            Span::styled(truncate(next, budget.saturating_sub(2)), theme::dim()),
        ];
    };
    [from, SEP, next].map(|part| Span::styled(part.to_string(), theme::dim())).into()
}

/// A key binding as it's shown everywhere: the key stands out, its description is dimmed.
fn key_hint(key: &'static str, desc: &'static str) -> [Span<'static>; 4] {
    [Span::styled(key, theme::amber()), Span::raw(" "), Span::styled(desc, theme::dim()), Span::raw("  ")]
}

/// The legend's keys: (key, action).
fn legend_keys(state: &AppState) -> Vec<(&'static str, &'static str)> {
    let on_artist = state.nav.focus == Pane::Tracks && matches!(state.nav.screen, Screen::Artist(_));
    let playing_shown = matches!(state.nav.screen, Screen::Tracks(_))
        && state.nav.list().is_some()
        && state.nav.list() == state.player.context.as_deref();

    let on_settings = state.nav.focus == Pane::Tracks && matches!(state.nav.screen, Screen::Settings { .. });

    let mut keys = Vec::new();
    if !state.nav.back.is_empty() || matches!(state.nav.screen, Screen::Settings { .. }) {
        keys.push(("Esc", "Back"));
    }
    if state.player.context.is_some() && !playing_shown {
        keys.push(("g", "Now playing"));
    }
    if on_artist {
        keys.extend([("⏎", "Open"), ("^⏎", "Play")]);
    } else if on_settings {
        keys.push(("←/→", "Change"));
    } else {
        keys.push(("⏎", "Play"));
    }
    keys.extend([("␣", "Pause"), ("n/p", "Skip"), ("s", "Shuffle"), ("r", "Repeat"), ("+/-", "Volume")]);
    // Resize's place goes to Reconnect while that can help.
    // With one pane there's nothing to resize, and switching is what's needed.
    let resize = if state.nav.one_pane { ("1/2", "Panel") } else { ("</>", "Resize") };
    keys.push(if state.can_reconnect() { ("R", "Reconnect") } else { resize });
    keys.extend([("/", "Search"), (":", "Commands")]);
    keys
}

/// The legend (`?`): one line over the bottom of `area`.
fn key_panel(f: &mut Frame, area: Rect, state: &AppState) {
    if area.height == 0 {
        return;
    }
    // As many lines as the keys need, a key never parted from its action.
    let mut lines = vec![Line::default()];
    for (key, desc) in legend_keys(state) {
        let hint = key_hint(key, desc);
        let width: usize = hint.iter().map(Span::width).sum();
        let line = lines.last().map_or(0, Line::width);
        if line > 0 && line + width > usize::from(area.width) {
            lines.push(Line::default());
        }
        if let Some(line) = lines.last_mut() {
            line.spans.extend(hint);
        }
    }
    let height = (lines.len() as u16).min(area.height);
    let rect = Rect { y: area.bottom() - height, height, ..area };
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), rect);
}

fn search_overlay(f: &mut Frame, area: Rect, state: &AppState, offset: &mut usize) {
    let Overlay::Search { query, category, selected } = &state.nav.overlay else {
        return;
    };
    let Search { results, total, fetched, loading_more } = &state.store.search;
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border(true))
        .title(Span::styled(" SEARCH ", theme::green_bold()));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let width = inner.width as usize;
    let tab = key_hint("Tab", category_label(*category));
    // A long query gives way, showing its end: "Tab" is never cut. 7 is "/ ", the
    // cursor and the gap; the hint's last span is only its trailing space.
    let shown = truncate_start(query, width.saturating_sub(7 + tab[..3].iter().map(Span::width).sum::<usize>()));
    let mut lines = vec![
        Line::from(
            vec![
                Span::styled("/ ", theme::green_bold()),
                Span::styled(shown, theme::white()),
                Span::styled("▊", theme::green()),
                Span::raw("    "),
            ]
            .into_iter()
            .chain(tab)
            .collect::<Vec<_>>(),
        ),
        Line::from(""),
    ];

    match results {
        Loadable::Loaded(res) if !res.is_empty() => {
            let counted = vec![
                Span::styled(category_label(*category).to_uppercase(), theme::cyan()),
                // Repeats are dropped, so once every page is in, the true count is what's listed.
                Span::styled(
                    if fetched >= total {
                        format!("  ·  {} results", res.len())
                    } else {
                        format!("  ·  {} of {}", res.len(), total)
                    },
                    theme::dim(),
                ),
            ];
            let keys = [("↑/↓", "Select"), ("⏎", "Open"), ("Esc", "Close")];
            // Short of room a whole hint goes, Select first, rather than any being cut.
            let header = (0..keys.len())
                .map(|from| {
                    let mut line = counted.clone();
                    line.push(Span::styled("  ·  ", theme::dim()));
                    line.extend(keys[from..].iter().flat_map(|&(k, v)| key_hint(k, v)));
                    line
                })
                // The last hint's trailing space may fall outside.
                .find(|line| line.iter().map(Span::width).sum::<usize>() <= width + 2)
                .unwrap_or(counted);
            lines.push(Line::from(header));
            let max = inner.height.saturating_sub(4) as usize;
            let start = scroll(offset, *selected, res.len(), max);
            let rows: Vec<(usize, String)> = match res {
                SearchResults::Tracks(v) => v
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i, format!("{} — {}", truncate(&t.title, 50), truncate(&t.artist_line(), 40))))
                    .collect(),
                SearchResults::Artists(v) => v.iter().enumerate().map(|(i, a)| (i, a.name.clone())).collect(),
                SearchResults::Albums(v) => v
                    .iter()
                    .enumerate()
                    .map(|(i, a)| (i, format!("{} — {}", truncate(&a.name, 40), truncate(&a.artist, 30))))
                    .collect(),
            };
            let playable = |i: usize| !matches!(res, SearchResults::Tracks(v) if !v[i].playable);
            for (i, text) in rows.into_iter().skip(start).take(max) {
                let style = if i == *selected { theme::result_cursor() } else { theme::white() };
                let style = if playable(i) { style } else { style.fg(theme::on(i == *selected).off) };
                let marker = if i == *selected { "▶ " } else { "  " };
                let text = truncate(&text, width.saturating_sub(2));
                lines.push(Line::from(Span::styled(format!("{marker}{text}"), style)));
            }
            if *loading_more {
                lines.push(Line::from(Span::styled("  loading more…", theme::dim())));
            }
        }
        Loadable::Loaded(_) => lines.push(Line::from(Span::styled("no results", theme::dim()))),
        Loadable::Loading => lines.push(Line::from(Span::styled("searching…", theme::dim()))),
        // The message itself is shown in full by the error toast.
        Loadable::Failed => lines.push(Line::from(Span::styled("search failed", theme::amber()))),
        // Typing: the query hasn't gone out yet, so there's nothing to show.
        Loadable::NotLoaded if state.sync.search_due.is_some() => {}
        _ if query.trim().len() >= 2 => lines.push(Line::from(Span::styled("Enter to search", theme::dim()))),
        _ => lines.push(Line::from(Span::styled("type to search", theme::dim()))),
    }

    f.render_widget(Paragraph::new(lines), inner);
}

fn command_line(f: &mut Frame, area: Rect, input: &str) {
    f.render_widget(Clear, area);
    // Room for ": " and the cursor.
    let shown = truncate_start(input, usize::from(area.width).saturating_sub(3));
    let line = Line::from(vec![
        Span::styled(": ", theme::green_bold()),
        Span::styled(shown, theme::white()),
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
    /// Cards per row on the artist page, as last drawn.
    artist_cols: u16,
    /// The library pane's limit in the window as last drawn, and whether it
    /// showed only one pane.
    library_max: u16,
    one_pane: bool,
    search: usize,
    /// What each list shows (playlists, artists, albums, songs, releases),
    /// kept while the state is the same.
    hits: [Option<Vec<usize>>; 5],
    /// What the terminal can draw, and the images it holds.
    pub covers: Covers,
}

impl Viewports {
    /// The state changed: what the lists show is worked out again.
    pub fn forget_lists(&mut self) {
        self.hits = Default::default();
    }

    pub fn artist_cols(&self) -> u16 {
        self.artist_cols.max(1)
    }

    pub fn layout(&self) -> (u16, bool) {
        (self.library_max, self.one_pane)
    }
}

fn progress_ratio(state: &AppState) -> f64 {
    match &state.player.track {
        Some(t) if !t.duration.is_zero() => state.player.display_progress().as_secs_f64() / t.duration.as_secs_f64(),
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

fn category_label(c: SearchCategory) -> &'static str {
    match c {
        SearchCategory::Songs => "Songs",
        SearchCategory::Artists => "Artists",
        SearchCategory::Albums => "Albums",
    }
}
