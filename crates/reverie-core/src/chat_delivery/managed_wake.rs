//! An observation window belongs to one provider generation. Offering a wake
//! records its spacing and attribution while the message remains unread.

const POLL_CHECKS: u8 = 20;
const POLL_INTERVAL_MS: u32 = 1_000;
const UNAVAILABLE_MS: f64 = 30_000.;
const DELIVERY_SPACING_MS: f64 = 8_000.;

pub fn delivery_ready(elapsed_ms: f64) -> bool {
    elapsed_ms >= DELIVERY_SPACING_MS
}

#[derive(Default)]
enum Poll {
    #[default]
    Idle,
    Checking(u8),
    Offered,
}

#[derive(Default)]
pub struct ManagedWake {
    poll: Poll,
    polled_at: Option<f64>,
    offered_at: Option<f64>,
}

impl ManagedWake {
    pub fn begin(&mut self, now: f64) -> bool {
        if !matches!(self.poll, Poll::Idle) {
            return false;
        }
        self.poll = Poll::Checking(POLL_CHECKS);
        self.polled_at = Some(now);
        true
    }

    pub fn next_check(&mut self) -> Option<u32> {
        let Poll::Checking(checks) = &mut self.poll else {
            return None;
        };
        *checks = checks.checked_sub(1)?;
        Some(POLL_INTERVAL_MS)
    }

    pub fn can_offer(&self, now: f64) -> bool {
        matches!(self.poll, Poll::Checking(_))
            && self
                .offered_at
                .is_none_or(|offered| delivery_ready(now - offered))
    }

    pub fn offer(&mut self, now: f64) -> bool {
        if !self.can_offer(now) {
            return false;
        }
        self.poll = Poll::Offered;
        self.offered_at = Some(now);
        true
    }

    pub fn offered_at(&self) -> Option<f64> {
        self.offered_at
    }

    pub fn end(&mut self) {
        self.poll = Poll::Idle;
    }

    pub fn unavailable(&self, now: f64) -> bool {
        matches!(self.poll, Poll::Idle)
            && self
                .polled_at
                .is_some_and(|polled| now - polled > UNAVAILABLE_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_poll_owns_its_whole_window_until_the_request_ends() {
        let mut wake = ManagedWake::default();
        assert!(wake.begin(100.));
        assert!(!wake.begin(200.));
        for _ in 0..POLL_CHECKS {
            assert_eq!(wake.next_check(), Some(POLL_INTERVAL_MS));
        }
        assert_eq!(wake.next_check(), None);
        assert!(!wake.unavailable(100. + UNAVAILABLE_MS + 1.));
        wake.end();
        assert!(!wake.unavailable(100. + UNAVAILABLE_MS));
        assert!(wake.unavailable(100. + UNAVAILABLE_MS + 1.));
    }

    #[test]
    fn wake_spacing_survives_poll_close_and_does_not_leak_to_another_provider() {
        let mut wake = ManagedWake::default();
        assert!(!wake.offer(100.));
        assert!(wake.begin(100.));
        assert!(wake.offer(100.));
        assert!(!wake.offer(100. + DELIVERY_SPACING_MS));
        wake.end();
        assert!(wake.begin(101.));
        assert!(!wake.offer(100. + DELIVERY_SPACING_MS - 1.));
        assert_eq!(wake.offered_at(), Some(100.));
        assert!(wake.offer(100. + DELIVERY_SPACING_MS));

        let mut replacement = ManagedWake::default();
        assert!(replacement.begin(101.));
        assert!(replacement.offer(101.));
        assert_eq!(replacement.offered_at(), Some(101.));
    }
}
