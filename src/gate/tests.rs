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

#[test]
fn calls_already_waiting_stand_back_after_a_429_and_several_dont_add_up() {
    let t0 = Instant::now();
    let mut g = GateState::new(t0);
    g.book_foreground(t0);
    let queued = g.book_foreground(t0);
    let quiet = t0 + Duration::from_secs(10);
    (0..3).for_each(|_| g.penalize(t0, 10));
    assert!(g.called_off(queued));
    assert_eq!(g.book_foreground(queued), quiet);
    assert!(!g.called_off(quiet), "booked after it, so it goes");
}
