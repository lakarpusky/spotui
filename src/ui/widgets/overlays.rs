//! What floats over the panels: messages, keys, search and the `:` line.

use crate::app::model::{Loadable, SearchCategory, SearchResults};
use crate::app::nav::{Overlay, Pane, Screen};
use crate::app::store::Search;
use crate::app::App;
use crate::ui::theme;
use crate::util::{scroll, truncate, truncate_start, wrap};
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

/// A message floating at the bottom of `area`, no frame: "icon text", the
/// wrapped lines lined up under the text.
pub(in crate::ui) fn toast(f: &mut Frame, area: Rect, icon: &str, msg: &str, style: Style) {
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

pub(in crate::ui) fn keys_hint() -> Line<'static> {
    Line::from(vec![Span::raw(" "), Span::styled("?", theme::amber()), Span::styled(" Keys ", theme::dim())])
}

/// A key binding as it's shown everywhere: the key stands out, its description is dimmed.
pub(in crate::ui) fn key_hint(key: &'static str, desc: &'static str) -> [Span<'static>; 4] {
    [Span::styled(key, theme::amber()), Span::raw(" "), Span::styled(desc, theme::dim()), Span::raw("  ")]
}

/// The legend's keys: (key, action).
pub(in crate::ui) fn legend_keys(state: &App) -> Vec<(&'static str, &'static str)> {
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
pub(in crate::ui) fn key_panel(f: &mut Frame, area: Rect, state: &App) {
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

pub(in crate::ui) fn search_overlay(f: &mut Frame, area: Rect, state: &App, offset: &mut usize) {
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

pub(in crate::ui) fn category_label(c: SearchCategory) -> &'static str {
    match c {
        SearchCategory::Songs => "Songs",
        SearchCategory::Artists => "Artists",
        SearchCategory::Albums => "Albums",
    }
}

pub(in crate::ui) fn command_line(f: &mut Frame, area: Rect, input: &str) {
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
