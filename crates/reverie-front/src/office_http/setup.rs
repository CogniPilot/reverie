//! Bound first-setup attempts by the observed connection source.
use super::Problem;
pub(super) use crate::owner_identity::Gate;
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

pub(super) const CLAIMED: Problem = Problem::new(
    409,
    "Account setup is unavailable; sign in or use host recovery",
);

#[derive(Default)]
pub(super) struct Attempts(HashMap<Option<IpAddr>, (Instant, u8)>);

const MAX_SOURCES: usize = 500;
const WINDOW_SECONDS: u64 = 60;
const LIMIT: Problem = Problem {
    status: 429,
    error: "Too many setup attempts; try again shortly",
    retry_after: Some(WINDOW_SECONDS),
};

impl Attempts {
    pub(super) fn admit(&mut self, source: Option<IpAddr>) -> Result<(), Problem> {
        self.admit_at(source, Instant::now())
    }

    fn admit_at(&mut self, source: Option<IpAddr>, now: Instant) -> Result<(), Problem> {
        self.0.retain(|_, (start, _)| {
            now.duration_since(*start) < Duration::from_secs(WINDOW_SECONDS)
        });
        if self.0.len() >= MAX_SOURCES && !self.0.contains_key(&source) {
            return Err(LIMIT);
        }
        let attempt = self.0.entry(source).or_insert((now, 0));
        if attempt.1 >= 5 {
            return Err(LIMIT);
        }
        attempt.1 += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn bounds_each_setup_source_and_expires_the_table() {
        let mut attempts = Attempts::default();
        let now = Instant::now();
        for _ in 0..5 {
            assert!(attempts.admit_at(None, now).is_ok());
        }
        assert_eq!(
            attempts.admit_at(None, now).unwrap_err().retry_after,
            Some(60)
        );
        for address in 1..u32::try_from(MAX_SOURCES).unwrap() {
            let source = IpAddr::V4(Ipv4Addr::from(address));
            assert!(attempts.admit_at(Some(source), now).is_ok());
        }
        let extra = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(attempts.admit_at(extra, now).unwrap_err().status, 429);
        let expired = now + Duration::from_secs(WINDOW_SECONDS);
        assert!(attempts.admit_at(extra, expired).is_ok());
        assert!(attempts.admit_at(None, expired).is_ok());
    }
}
