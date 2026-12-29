//! The player bar.

use crate::app::App;
use crate::ui::covers::Covers;
use crate::ui::theme;
use crate::ui::view::*;
use crate::ui::widgets::*;
use crate::util::{fmt_duration, truncate};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

pub(in crate::ui) fn now_playing_bar(f: &mut Frame, area: Rect, state: &App, covers: &mut Covers) {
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

/// What the player keeps beside the song for the two times, with no progress bar.
pub(in crate::ui) const TIMES_W: u16 = 16;

/// "100%" and the gap before it.
pub(in crate::ui) const VOLUME_W: usize = 6;

/// Extra space between the song's text and the progress bar.
pub(in crate::ui) const SONG_GAP: u16 = 5;

/// The longer of the two bars shown with nothing playing.
pub(in crate::ui) const NO_SONG_W: usize = 16;

/// Less room than this says nothing readable about what's next.
pub(in crate::ui) const UP_NEXT_MIN: usize = 16;

/// "List ▸ Next song", dimmed: the playing list and the song after this one.
/// The list is named only when both fit whole.
pub(in crate::ui) fn up_next(from: Option<&str>, next: &str, budget: usize) -> Vec<Span<'static>> {
    const SEP: &str = " ▸ ";
    let Some(from) = from.filter(|from| from.width() + SEP.width() + next.width() <= budget) else {
        return vec![
            Span::styled("▸ ", theme::dim()),
            Span::styled(truncate(next, budget.saturating_sub(2)), theme::dim()),
        ];
    };
    [from, SEP, next].map(|part| Span::styled(part.to_string(), theme::dim())).into()
}

pub(in crate::ui) fn progress_ratio(state: &App) -> f64 {
    match &state.player.track {
        Some(t) if !t.duration.is_zero() => state.player.display_progress().as_secs_f64() / t.duration.as_secs_f64(),
        _ => 0.0,
    }
}

pub(in crate::ui) fn gauge(width: usize, ratio: f64, fill: char, empty: char) -> Vec<Span<'static>> {
    let w = width.max(1);
    let filled = ((ratio.clamp(0.0, 1.0)) * w as f64).round() as usize;
    vec![
        Span::styled(fill.to_string().repeat(filled), theme::green()),
        Span::styled(empty.to_string().repeat(w - filled), theme::dim()),
    ]
}

/// Nothing playing: the cover and its two lines of text as blank shapes, so
/// the corner isn't empty.
pub(in crate::ui) fn no_song(f: &mut Frame, area: Rect) {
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
