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

use crate::app::ports::PortError;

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

/// How carefully a background job calls.
#[derive(Clone, Copy)]
pub struct Pace {
    /// It goes only while the window holds fewer calls than this, whoever's.
    budget: usize,
    /// The least time since the last call, whoever's. Doubled by each 429.
    apart: Duration,
}

/// A playlist's length: a call or two per row.
pub const LENGTHS: Pace = Pace { budget: BUDGET, apart: SPACING };
/// Reading a changed list again: many calls nobody waits for. Spotify doesn't
/// publish its limit, so this takes it to be very low: never two calls close
/// together, and none on top of a busy half minute.
pub const UPDATE: Pace = Pace { budget: 5, apart: Duration::from_secs(6) };

/// Told of each new try of a call: what failed, which try, out of how many.
pub type OnRetry = Box<dyn Fn(&PortError, usize, usize) + Send + Sync>;

tokio::task_local! {
    /// Set by the runtime on each effect's task; `None` for the user's own.
    pub static BACKGROUND: Option<Pace>;
    /// Set by the runtime, so a wait for another try doesn't go unexplained.
    pub static ON_RETRY: OnRetry;
}

pub fn retrying(failed: &PortError, attempt: usize, of: usize) {
    let _ = ON_RETRY.try_with(|tell| tell(failed, attempt, of));
}

fn background_pace() -> Option<Pace> {
    BACKGROUND.try_with(|b| *b).unwrap_or(None)
}

/// Whether the call being made is one nobody asked for.
pub fn in_background() -> bool {
    background_pace().is_some()
}

pub struct RateGate(tokio::sync::Mutex<GateState>);

struct GateState {
    /// Earliest time the next call may go.
    next: Instant,
    /// When the calls of the last `WINDOW` went (or are due to go).
    recent: VecDeque<Instant>,
    last_foreground: Instant,
    /// Spotify asked for quiet until then.
    held_until: Instant,
    background_paused_until: Instant,
    /// 429s so far, several at once counted as one.
    limited: u32,
}

impl GateState {
    fn new(now: Instant) -> Self {
        Self {
            next: now,
            recent: VecDeque::new(),
            last_foreground: now,
            held_until: now,
            background_paused_until: now,
            limited: 0,
        }
    }

    /// When the window holds fewer than `budget` calls.
    fn budget_ready(&mut self, now: Instant, budget: usize) -> Instant {
        while self.recent.front().is_some_and(|&t| t + WINDOW <= now) {
            self.recent.pop_front();
        }
        match self.recent.len().checked_sub(budget) {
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
        let at = self.next.max(self.budget_ready(now, BUDGET)).max(now);
        self.take(at);
        self.last_foreground = at;
        at
    }

    /// When a background call may go, unless a user's comes first.
    fn background_ready(&mut self, now: Instant, pace: Pace) -> Instant {
        let budget = self.budget_ready(now, pace.budget);
        let apart = self.recent.back().map_or(now, |&last| last + pace.apart * 2u32.pow(self.limited.min(5)));
        self.next.max(budget).max(apart).max(self.last_foreground + IDLE).max(self.background_paused_until)
    }

    /// Whether a 429 came while the call booked for `at` waited; it gives up
    /// its slot and books again.
    fn called_off(&mut self, at: Instant) -> bool {
        let off = at < self.held_until;
        if off {
            self.recent.retain(|&t| t != at);
        }
        off
    }

    fn penalize(&mut self, now: Instant, secs: u64) {
        if now >= self.held_until {
            self.limited += 1;
        }
        // Several at once ask for the same quiet, so they don't add up.
        self.held_until = self.held_until.max(now + Duration::from_secs(secs.min(MAX_RETRY_WAIT)));
        self.next = self.next.max(self.held_until);
        let pause = now + BACKGROUND_PAUSE.max(Duration::from_secs(secs));
        self.background_paused_until = self.background_paused_until.max(pause);
    }
}

impl RateGate {
    pub fn new() -> Self {
        Self(tokio::sync::Mutex::new(GateState::new(Instant::now())))
    }

    /// Wait for this task's turn to make one call.
    pub async fn wait(&self) {
        let background = background_pace();
        loop {
            let mut g = self.0.lock().await;
            let now = Instant::now();
            if let Some(pace) = background {
                let ready = g.background_ready(now, pace);
                if ready <= now {
                    g.take(now);
                    return;
                }
                drop(g);
                // Then re-check: a user call may have come in meanwhile.
                tokio::time::sleep(ready - now).await;
            } else {
                let at = g.book_foreground(now);
                drop(g);
                tokio::time::sleep(at - now).await;
                if !self.0.lock().await.called_off(at) {
                    return;
                }
            }
        }
    }

    /// Hold every call back after a 429.
    pub async fn penalize(&self, secs: u64) {
        self.0.lock().await.penalize(Instant::now(), secs);
    }
}

// Tests check `GateState`, the pure booking logic with time passed in;
// it is private, so they stay a child module.
#[cfg(test)]
mod tests;
