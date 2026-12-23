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

/// When each of `n` calls of a job goes, starting at `now` with nobody else calling.
fn job(g: &mut GateState, mut now: Instant, pace: Pace, n: usize) -> Vec<Instant> {
    let mut sent = Vec::new();
    for _ in 0..n {
        now = g.background_ready(now, pace).max(now);
        g.take(now);
        sent.push(now);
    }
    sent
}

#[test]
fn an_update_never_bursts_and_stays_off_a_busy_half_minute() {
    let t0 = Instant::now();
    let mut g = GateState::new(t0);
    let sent = job(&mut g, t0 + IDLE, UPDATE, 50);
    assert!(sent.windows(2).all(|w| w[1] - w[0] >= Duration::from_secs(6)));
    assert!(sent.windows(6).all(|w| w[5] - w[0] >= WINDOW), "5 in any 30 s, a quarter of our own cap");
    // The user's own calls go at once whatever it's doing, and it waits for them.
    let now = *sent.last().unwrap() + SPACING;
    assert_eq!(g.book_foreground(now), now);
    let busy = (0..5).map(|_| g.book_foreground(now)).last().unwrap();
    assert!(g.background_ready(busy, UPDATE) >= now + WINDOW, "those five fill what it allows itself");
}

#[test]
fn each_429_slows_an_update_down_for_good() {
    let t0 = Instant::now();
    let mut g = GateState::new(t0);
    let apart = |g: &mut GateState, now| {
        let sent = job(g, now, UPDATE, 2);
        sent[1] - sent[0]
    };
    assert_eq!(apart(&mut g, t0 + IDLE), Duration::from_secs(6));
    let now = t0 + WINDOW;
    (0..3).for_each(|_| g.penalize(now, 1));
    assert!(g.background_ready(now, UPDATE) >= now + BACKGROUND_PAUSE);
    assert_eq!(apart(&mut g, now + BACKGROUND_PAUSE), Duration::from_secs(12), "three at once are one");
    let now = now + BACKGROUND_PAUSE * 2;
    g.penalize(now, 1);
    assert_eq!(apart(&mut g, now + BACKGROUND_PAUSE), Duration::from_secs(24));
}
