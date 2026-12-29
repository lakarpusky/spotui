//! The settings page.

use crate::app::model::RepeatMode;
use crate::app::nav::Pane;
use crate::app::settings::{CoverEra, Row, ViewMode};
use crate::app::App;
use crate::ui::theme;
use crate::util::{cell, truncate};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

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
