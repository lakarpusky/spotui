//! Error toasts: readable text and expiry.

use super::*;

#[test]
fn blank_error_gets_readable_text() {
    let mut s = AppState::new();
    reduce(&mut s, Action::PortFailed("  ".into()));
    assert!(s.last_error.as_deref().is_some_and(|m| !m.trim().is_empty()));
}

#[test]
fn errors_expire_on_tick() {
    let mut s = AppState::new();
    reduce(&mut s, Action::PortFailed("boom".into()));
    reduce(&mut s, Action::Tick);
    assert!(s.last_error.is_some());
    s.error_at = Instant::now() - ERROR_TTL;
    reduce(&mut s, Action::Tick);
    assert!(s.last_error.is_none());
}
