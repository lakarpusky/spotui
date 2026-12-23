//! The runtime's waits after a rate limit: each try is one more call.

use std::cell::Cell;

use super::{wait_out_limits, Outcome};
use crate::app::ports::PortError;
use crate::app::Effect;
use crate::gate::RateGate;

/// A call that is rate limited `limited` times, then succeeds; with what came
/// of it and how often it ran.
async fn run(effect: Effect, limited: u32, retry_after: u64) -> (Option<Outcome>, u32) {
    let calls = Cell::new(0);
    let call = || {
        calls.set(calls.get() + 1);
        let now = calls.get();
        async move {
            if now <= limited {
                Err(PortError::RateLimited { retry_after: Some(retry_after) })
            } else {
                Ok(None)
            }
        }
    };
    let outcome = wait_out_limits(&effect, &RateGate::new(), call).await;
    (outcome, calls.get())
}

fn page() -> Effect {
    Effect::FetchAlbums { offset: 0 }
}

fn length() -> Effect {
    Effect::FetchPlaylistLengths { uri: "p".into(), offset: 0 }
}

#[tokio::test]
async fn a_short_limit_is_tried_again_three_times_at_most() {
    let (outcome, calls) = run(page(), 1, 1).await;
    assert!(matches!(outcome, Some(Ok(None))));
    assert_eq!(calls, 2);

    let (outcome, calls) = run(page(), 99, 1).await;
    assert!(matches!(outcome, Some(Err(PortError::Other(_)))), "said, not retried by anyone else");
    assert_eq!(calls, 4);
}

#[tokio::test]
async fn a_long_wait_isnt_tried_again() {
    assert_eq!(run(page(), 99, 60).await.1, 1);
}

#[tokio::test]
async fn a_background_job_gives_up_without_a_word() {
    let (outcome, _) = run(length(), 99, 60).await;
    assert!(outcome.is_none());
}
