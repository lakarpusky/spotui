//! Fixed-width cells, wrapping, scrolling and durations.

use std::time::Duration;

use unicode_width::UnicodeWidthStr;

use crate::ui::text::{column, fmt_length, scroll, wrap};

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
fn wrap_splits_words_longer_than_a_line() {
    assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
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
