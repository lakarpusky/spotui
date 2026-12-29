//! The main panel: the track list, and the settings page over it.

use crate::app::model::RepeatMode;
use crate::app::nav::{Pane, Screen};
use crate::app::settings::{CoverEra, Row, Theme, ViewMode};
use crate::app::App;
use crate::ui::theme;
use crate::ui::view::*;
use crate::ui::widgets::*;
use crate::util::{cell, column, fmt_duration, or_placeholder, rcell, scroll, truncate};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Padding, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

/// A pane's inside: what it lists, and the now-playing bar fixed at the bottom.
/// The list stops at the panel.
pub(in crate::ui) fn with_player(inner: Rect) -> std::rc::Rc<[Rect]> {
    const NP_HEIGHT: u16 = 3;
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(NP_HEIGHT)])
        .split(inner)
}

pub(in crate::ui) fn tracks_pane(f: &mut Frame, area: Rect, state: &App, view: &mut Viewports) -> Rect {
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

/// The track list, with its column names in a full-width window.
pub(in crate::ui) fn track_list(
    f: &mut Frame,
    list_area: Rect,
    state: &App,
    offset: &mut usize,
    kept: &mut Option<Vec<usize>>,
) {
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

/// Settings in groups, a line each: the name with every choice (the current one
/// green). The cursor lights its texts, without a ground. Below, what the
/// picked option is for.
pub(in crate::ui) fn settings_page(f: &mut Frame, area: Rect, state: &App, picked: usize, images: bool) {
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
            Row::Theme => {
                let is = |theme| state.settings.theme == theme;
                let themes = vec![choice("dark", is(Theme::Dark)), dot(), choice("light", is(Theme::Light))];
                ("Theme", themes)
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
        Row::Theme => "The colors of spotui, its background included",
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
