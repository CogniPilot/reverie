//! Bound first-setup attempts for the standalone loopback listener.
use super::Problem;
pub(super) use crate::owner_identity::Gate;
use std::time::{Duration, Instant};

pub(super) const CLAIMED: Problem = Problem::new(
    409,
    "Account setup is unavailable; sign in or use host recovery",
);

#[derive(Default)]
pub(super) struct Attempts(Option<(Instant, u8)>);

impl Attempts {
    /// All HTTP connections on this mode's loopback listeners share one source.
    pub(super) fn admit(&mut self) -> Result<(), Problem> {
        let now = Instant::now();
        let attempt = self.0.get_or_insert((now, 0));
        if now.duration_since(attempt.0) >= Duration::from_secs(60) {
            *attempt = (now, 0);
        }
        if attempt.1 >= 5 {
            return Err(Problem::retry(false, 60));
        }
        attempt.1 += 1;
        Ok(())
    }
}
