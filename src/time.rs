use std::time::{Duration, Instant};

/// now returns a monotonically Increasing stopwatch like Instant
pub fn now() -> Instant {
    Instant::now()
}

/// deadline_in returns the Instant remaining from the given duration
pub fn deadline_in(d: Duration) -> Instant {
    Instant::now() + d
}

/// expired checks whether the given deadline is expired at the current Instant.
pub fn expired(deadline: Instant) -> bool {
    Instant::now() >= deadline
}

/// remaining returns the remaining instant to reach the deadline
pub fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn deadline_is_in_future() {
        let now = Instant::now();
        let deadline = deadline_in(Duration::from_secs(5));
        assert!(deadline >= now + Duration::from_secs(5));
    }

    #[test]
    fn expired_instants_returns_true() {
        let one_sec_ago = Instant::now() - Duration::from_secs(1);
        let actual_is_true = expired(one_sec_ago);
        assert!(actual_is_true)
    }

    #[test]
    fn non_expired_instants_returns_false() {
        let five_secs_in_future = Instant::now() + Duration::from_secs(5);
        let is_expired = expired(five_secs_in_future);
        assert!(!is_expired)
    }

    #[test]
    fn expired_deadline_returns_zero_remaining() {
        let one_sec_ago = Instant::now() - Duration::from_secs(1);
        let r = remaining(one_sec_ago);
        assert_eq!(r, Duration::ZERO);
    }

    #[test]
    fn nonexpired_deadline_returns_positive_remaining() {
        let ten_secs_after = Instant::now() + Duration::from_secs(10);
        let r = remaining(ten_secs_after);
        assert_ne!(r, Duration::ZERO)
    }
}
