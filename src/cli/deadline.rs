//! Request budgets shared by synchronous daemon work on the current thread.

use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) const QUEUED_TIMEOUT: &str = "timed out waiting for the instance";

pub(crate) struct DeadlineGuard;

impl Drop for DeadlineGuard {
    fn drop(&mut self) {
        DEADLINE.set(None);
    }
}

pub(crate) fn enter(deadline: Instant) -> DeadlineGuard {
    DEADLINE.set(Some(deadline));
    DeadlineGuard
}

pub(crate) fn expired() -> bool {
    DEADLINE
        .get()
        .is_some_and(|deadline| Instant::now() >= deadline)
}

pub(crate) fn remaining(cap: Duration) -> Duration {
    DEADLINE.get().map_or(cap, |deadline| {
        cap.min(deadline.saturating_duration_since(Instant::now()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn remaining_caps_at_deadline() {
        let _guard = enter(Instant::now() + Duration::from_secs(60));
        let remaining = remaining(Duration::from_secs(120));
        assert!(remaining > Duration::ZERO);
        assert!(remaining <= Duration::from_secs(60));
        assert_eq!(
            super::remaining(Duration::from_secs(1)),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn expired_after_deadline() {
        let _guard = enter(Instant::now() - Duration::from_secs(1));
        assert!(expired());
        assert_eq!(remaining(Duration::from_secs(30)), Duration::ZERO);
    }

    #[test]
    fn no_deadline_is_passthrough() {
        assert!(!expired());
        assert_eq!(remaining(Duration::from_secs(30)), Duration::from_secs(30));
    }

    #[test]
    fn guard_clears_on_drop() {
        {
            let _guard = enter(Instant::now() - Duration::from_secs(1));
            assert!(expired());
        }
        assert!(!expired());
        assert_eq!(remaining(Duration::from_secs(30)), Duration::from_secs(30));
    }
}
