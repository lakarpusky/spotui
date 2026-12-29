//! How long each step takes, written to the log. Grep it for `took`.

use std::borrow::Cow;
use std::time::{Duration, Instant};

/// A frame longer than this is felt.
pub const SLOW: Duration = Duration::from_millis(16);

/// Logs its step when dropped, so an early return is timed too.
pub struct Timer {
    step: Cow<'static, str>,
    since: Instant,
}

pub fn start(step: impl Into<Cow<'static, str>>) -> Timer {
    Timer { step: step.into(), since: Instant::now() }
}

impl Drop for Timer {
    fn drop(&mut self) {
        took(&self.step, self.since.elapsed());
    }
}

pub fn took(step: &str, time: Duration) {
    tracing::info!(step, ms = %ms(time), "took");
}

fn ms(time: Duration) -> String {
    format!("{:.1}", time.as_secs_f64() * 1000.0)
}

/// For what runs too often to log each time: the slow ones, and a total at the end.
#[derive(Default)]
pub struct Tally {
    count: u32,
    total: Duration,
    max: Duration,
}

impl Tally {
    pub fn add(&mut self, step: &str, time: Duration) {
        self.count += 1;
        self.total += time;
        self.max = self.max.max(time);
        if time >= SLOW {
            took(step, time);
        }
    }

    pub fn report(&self, step: &str) {
        let average = self.total / self.count.max(1);
        tracing::info!(step, count = self.count, average_ms = %ms(average), max_ms = %ms(self.max), "took in all");
    }
}
