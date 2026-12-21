//! The one choke point for Web API traffic. Every HTTP call to the Web API
//! waits here right before it goes out (in `WebAuth`), so no effect, loop or
//! retry can slip past the spacing or the budget, and answers served from the
//! disk cache cost nothing.
//!
//! Two priorities: the user's calls go first; background calls only go once
//! those have been quiet for `IDLE`, and stand down after any 429. The runtime
//! marks a background effect's task with `BACKGROUND`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Minimum time between any two calls.
const SPACING: Duration = Duration::from_millis(300);
/// Background calls wait until the user's own calls have been quiet this long.
const IDLE: Duration = Duration::from_secs(2);
/// After a 429, background calls stand down at least this long.
const BACKGROUND_PAUSE: Duration = Duration::from_secs(3 * 60);
/// A local cap on calls per rolling window, well under what Spotify allows,
/// so no burst of use ever reaches its limit. Spacing alone would allow 100.
const BUDGET: usize = 20;
const WINDOW: Duration = Duration::from_secs(30);
/// The longest a user's call waits on a 429 before giving up.
pub const MAX_RETRY_WAIT: u64 = 32;

tokio::task_local! {
    /// Set by the runtime on a background effect's task.
    pub static BACKGROUND: bool;
}

fn is_background() -> bool {
    BACKGROUND.try_with(|b| *b).unwrap_or(false)
}

pub struct RateGate(tokio::sync::Mutex<GateState>);

struct GateState {
    /// Earliest time the next call may go.
    next: Instant,
    /// When the calls of the last `WINDOW` went (or are due to go).
    recent: VecDeque<Instant>,
    last_foreground: Instant,
    background_paused_until: Instant,
}

impl GateState {
    fn new(now: Instant) -> Self {
        Self { next: now, recent: VecDeque::new(), last_foreground: now, background_paused_until: now }
    }

    /// When the window has room for one more call.
    fn budget_ready(&mut self, now: Instant) -> Instant {
        while self.recent.front().is_some_and(|&t| t + WINDOW <= now) {
            self.recent.pop_front();
        }
        match self.recent.len().checked_sub(BUDGET) {
            Some(i) => self.recent[i] + WINDOW,
            None => now,
        }
    }

    fn take(&mut self, at: Instant) {
        self.next = at + SPACING;
        self.recent.push_back(at);
    }

    /// Book the next slot for a user call; returns when it may go.
    fn book_foreground(&mut self, now: Instant) -> Instant {
        let at = self.next.max(self.budget_ready(now)).max(now);
        self.take(at);
        self.last_foreground = at;
        at
    }
}

impl RateGate {
    pub fn new() -> Self {
        Self(tokio::sync::Mutex::new(GateState::new(Instant::now())))
    }

    /// Wait for this task's turn to make one call.
    pub async fn wait(&self) {
        let background = is_background();
        loop {
            let dur = {
                let mut g = self.0.lock().await;
                let now = Instant::now();
                if background {
                    let budget = g.budget_ready(now);
                    let ready = g.next.max(budget).max(g.last_foreground + IDLE).max(g.background_paused_until);
                    if ready <= now {
                        g.take(now);
                        return;
                    }
                    ready - now
                } else {
                    g.book_foreground(now) - now
                }
            };
            if !dur.is_zero() {
                tokio::time::sleep(dur).await;
            }
            if !background {
                return;
            }
            // Background: re-check, a user call may have come in meanwhile.
        }
    }

    /// Hold every call back after a 429.
    pub async fn penalize(&self, secs: u64) {
        let mut g = self.0.lock().await;
        let now = Instant::now();
        g.next = g.next.max(now) + Duration::from_secs(secs.min(MAX_RETRY_WAIT));
        g.background_paused_until = now + BACKGROUND_PAUSE.max(Duration::from_secs(secs));
    }
}

#[cfg(test)]
mod tests {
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
}
