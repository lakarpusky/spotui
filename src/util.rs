//! Text layout helpers for the panes: fixed-width cells, wrapping, scrolling,
//! durations. Widths are terminal columns, not chars: CJK and emoji take two.

use std::time::Duration;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Columns `s` takes once drawn: ratatui lays text out a grapheme at a time.
pub fn drawn(s: &str) -> usize {
    s.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// Bytes of the graphemes, taken in order, that fit `w` columns.
fn fit<'a>(graphemes: impl Iterator<Item = &'a str>, w: usize) -> usize {
    let mut used = 0;
    let fits = |g: &&str| {
        used += g.width();
        used <= w
    };
    graphemes.take_while(fits).map(str::len).sum()
}

/// First visible row, like a normal list: it moves only when the cursor would
/// leave the view, and never scrolls past the end leaving empty rows below.
pub fn scroll(offset: &mut usize, selected: usize, len: usize, height: usize) -> usize {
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

/// Left-aligned cell: truncate (with ellipsis) or pad to exactly `w` columns.
pub fn cell(s: &str, w: usize) -> String {
    let t = truncate(s, w);
    let pad = w.saturating_sub(drawn(&t));
    format!("{t}{}", " ".repeat(pad))
}

/// A table column: like `cell`, but always leaves a 1-column gap before the next.
pub fn column(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    format!("{} ", cell(s, w - 1))
}

/// Right-aligned cell of width `w`.
pub fn rcell(s: &str, w: usize) -> String {
    let t = truncate(s, w);
    format!("{}{t}", " ".repeat(w.saturating_sub(drawn(&t))))
}

pub fn or_placeholder(s: &str) -> &str {
    if s.trim().is_empty() {
        "—"
    } else {
        s
    }
}

/// Word-wrap to lines of at most `w` columns; a word longer than a line is split.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let mut word = word.to_string();
        loop {
            let gap = usize::from(!cur.is_empty());
            if drawn(&cur) + gap + drawn(&word) <= w {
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
pub fn split_at_width(s: &str, w: usize) -> (String, String) {
    let at = match fit(s.graphemes(true), w) {
        0 => s.graphemes(true).next().map_or(0, str::len),
        fits => fits,
    };
    (s[..at].to_string(), s[at..].to_string())
}

/// Cut to at most `max` columns, ending in `…` when cut.
pub fn truncate(s: &str, max: usize) -> String {
    if drawn(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    format!("{}…", &s[..fit(s.graphemes(true), max - 1)])
}

/// The end of `s` in at most `max` columns, starting with `…` when cut, so what
/// is being typed stays in sight.
pub fn truncate_start(s: &str, max: usize) -> String {
    if drawn(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    format!("…{}", &s[s.len() - fit(s.graphemes(true).rev(), max - 1)..])
}

/// A long span in words-ish form: "2h 41m", "45m", "<1m".
pub fn fmt_length(d: Duration) -> String {
    let mins = d.as_secs() / 60;
    match (mins / 60, mins % 60) {
        (0, 0) => "<1m".into(),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m}m"),
    }
}

pub fn fmt_duration(d: Duration) -> String {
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

pub fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
