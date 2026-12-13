//! Sampling policy for an account's weekly usage history.
const BUCKET_MS: f64 = 5.0 * 60_000.0;
const RETENTION_MS: f64 = 8.0 * 24.0 * 3_600_000.0;
pub const STATUSLINE_STALE_MS: u64 = 30 * 60_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SampleAction {
    Ignore,
    Replace,
    Append,
}

pub fn within_retention(stored_at: f64, observed_at: f64) -> bool {
    stored_at > observed_at - RETENTION_MS
}

pub fn action(latest_at: Option<f64>, observed_at: f64) -> SampleAction {
    match latest_at {
        Some(latest) if observed_at < latest => SampleAction::Ignore,
        Some(latest) if (latest / BUCKET_MS).floor() == (observed_at / BUCKET_MS).floor() => {
            SampleAction::Replace
        }
        _ => SampleAction::Append,
    }
}

pub fn fresh_statusline(observed_at: f64, reported_at: f64) -> bool {
    reported_at >= stale_before(observed_at)
}

pub fn stale_before(observed_at: f64) -> f64 {
    observed_at - STATUSLINE_STALE_MS as f64
}

#[cfg(test)]
mod tests {
    use super::{SampleAction, action, fresh_statusline, within_retention};

    #[test]
    fn retains_fixed_buckets_even_when_polled_continuously() {
        let mut times = Vec::new();
        for minute in 0..=20 {
            let time = f64::from(minute) * 60_000.0;
            match action(times.last().copied(), time) {
                SampleAction::Replace => *times.last_mut().unwrap() = time,
                SampleAction::Append => times.push(time),
                SampleAction::Ignore => panic!("ordered poll ignored"),
            }
        }
        assert_eq!(
            times,
            [240_000.0, 540_000.0, 840_000.0, 1_140_000.0, 1_200_000.0]
        );
        assert_eq!(action(Some(300_000.0), 299_999.0), SampleAction::Ignore);
        assert_eq!(action(Some(299_999.0), 300_000.0), SampleAction::Append);
        assert!(!within_retention(0.0, super::RETENTION_MS));
        assert!(fresh_statusline(1_800_000.0, 0.0));
        assert!(!fresh_statusline(1_800_001.0, 0.0));
    }
}
