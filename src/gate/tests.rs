//! Spacing and the rolling budget, on simulated time.

use super::*;

#[test]
fn calls_are_spaced() {
    let t0 = Instant::now();
    let mut g = GateState::new(t0);
    assert_eq!(g.book_foreground(t0), t0);
    assert_eq!(g.book_foreground(t0), t0 + SPACING);
}

#[test]
fn a_full_window_holds_the_next_call_back() {
    let t0 = Instant::now();
    let mut g = GateState::new(t0);
    let first = g.book_foreground(t0);
    for _ in 1..BUDGET {
        g.book_foreground(t0);
    }
    // 20 calls booked: the 21st waits until the first leaves the window.
    assert_eq!(g.book_foreground(t0), first + WINDOW);
}
