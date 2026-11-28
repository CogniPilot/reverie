//! How long a server that exited on its own waits before it is started again.
use std::time::Duration;

/// The wait after the first failure. Each further failure doubles it.
pub(crate) const FIRST: Duration = Duration::from_secs(5);
/// The longest wait between two starts.
pub(crate) const LONGEST: Duration = Duration::from_secs(5 * 60);
/// A server that has answered for this long has recovered: the next failure waits [`FIRST`] again.
pub(crate) const STABLE: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(crate) struct Backoff {
    failures: u32,
}

impl Backoff {
    /// The wait before the next start, counting one more failure.
    pub(crate) fn next(&mut self) -> Duration {
        let factor = 1_u32.checked_shl(self.failures).unwrap_or(u32::MAX);
        self.failures = self.failures.saturating_add(1);
        FIRST.saturating_mul(factor).min(LONGEST)
    }

    pub(crate) fn reset(&mut self) {
        self.failures = 0;
    }

    /// Failures since the server last recovered or was stopped on request.
    pub(crate) fn failures(&self) -> u32 {
        self.failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_from_five_seconds_to_five_minutes_and_starts_again_after_a_reset() {
        let mut backoff = Backoff::default();
        let waits: Vec<u64> = (0..9).map(|_| backoff.next().as_secs()).collect();
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
        assert_eq!(backoff.failures(), 9);
        for _ in 0..40 {
            assert_eq!(backoff.next(), LONGEST);
        }
        backoff.reset();
        assert_eq!(backoff.failures(), 0);
        assert_eq!(backoff.next(), FIRST);
    }
}
