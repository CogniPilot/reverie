//! The running writer's acknowledged revision and retry window.

use crate::error::{Result, StoreError, StoreFault, need};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const FIRST_RETRY_MS: u32 = 2_000;
const MAX_RETRY_MS: u32 = 60_000;
const FAILURES_BEFORE_BACKOFF: u8 = 3;

#[derive(Default)]
enum ObservedRevision {
    #[default]
    Unobserved,
    Missing,
    Present(Arc<[u8]>),
}

/// Every definite failure schedules a wake. Only repeated failures defer new saves.
#[must_use]
pub struct SaveRetry {
    pub delay_ms: u32,
    pub opened: bool,
}

#[derive(Default)]
struct RetryWindow {
    failures: u8,
    delay_ms: u32,
    until_ms: f64,
}

impl RetryWindow {
    fn record_failure(&mut self, now_ms: f64) -> SaveRetry {
        self.failures = self.failures.saturating_add(1);
        if self.failures < FAILURES_BEFORE_BACKOFF {
            return SaveRetry {
                delay_ms: FIRST_RETRY_MS,
                opened: false,
            };
        }
        let opened = self.delay_ms == 0;
        self.delay_ms = (self.delay_ms * 2).clamp(FIRST_RETRY_MS, MAX_RETRY_MS);
        self.until_ms = now_ms + f64::from(self.delay_ms);
        SaveRetry {
            delay_ms: self.delay_ms,
            opened,
        }
    }
}

/// Holds the original disk revision independently of the memory being saved.
pub struct MainStatePublication {
    path: PathBuf,
    revision: ObservedRevision,
    retry: RetryWindow,
}

impl MainStatePublication {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            revision: ObservedRevision::Unobserved,
            retry: RetryWindow::default(),
        }
    }

    /// Record the initial main-file read before parsing or falling back to a backup.
    pub fn observe_initial(&mut self, bytes: Option<&[u8]>) {
        if !matches!(self.revision, ObservedRevision::Unobserved) {
            return;
        }
        self.revision = match bytes {
            None => ObservedRevision::Missing,
            Some(bytes) if std::str::from_utf8(bytes).is_ok() => {
                ObservedRevision::Present(Arc::from(bytes))
            }
            Some(_) => ObservedRevision::Unobserved,
        };
    }

    fn observed(&self) -> Result<Option<&Arc<[u8]>>> {
        match &self.revision {
            ObservedRevision::Unobserved => Err(StoreError::Refused(StoreFault::Changed)),
            ObservedRevision::Missing => Ok(None),
            ObservedRevision::Present(bytes) => Ok(Some(bytes)),
        }
    }

    /// Bind ordinary and acknowledged publications to this writer's file and read.
    pub fn expected(&self, path: &Path) -> Result<Option<Arc<[u8]>>> {
        need(path == self.path, StoreFault::InvalidPath)?;
        self.observed().map(|revision| revision.cloned())
    }

    /// An unavailable initial read cannot prove vacancy or authorize recovery.
    #[must_use]
    pub fn matches_observed(&self, bytes: Option<&[u8]>) -> bool {
        self.observed()
            .is_ok_and(|revision| revision.map(AsRef::as_ref) == bytes)
    }

    /// Advance only after the transaction and its caller's post-write check succeed.
    pub fn record_acknowledged(&mut self, bytes: String) -> bool {
        self.revision = ObservedRevision::Present(Arc::from(bytes.into_bytes()));
        self.reset_retry()
    }

    pub fn record_failure(&mut self, now_ms: f64) -> SaveRetry {
        self.retry.record_failure(now_ms)
    }

    /// Use the same monotonic clock as record_failure. A timer may wake early.
    /// Re-arm it for the remaining whole milliseconds, rounded up.
    #[must_use]
    pub fn retry_delay_ms(&self, now_ms: f64) -> f64 {
        (self.retry.until_ms - now_ms)
            .clamp(0.0, f64::from(self.retry.delay_ms))
            .ceil()
    }

    pub fn reset_retry(&mut self) -> bool {
        std::mem::take(&mut self.retry).delay_ms != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_remembers_absence_and_preserves_the_original_bytes() {
        let mut writer = MainStatePublication::new("state.json".into());
        let path = Path::new("state.json");
        assert!(writer.expected(path).is_err());
        assert!(!writer.matches_observed(None));
        writer.observe_initial(Some(b"\xff"));
        assert!(writer.expected(path).is_err());
        writer.observe_initial(None);
        assert!(writer.matches_observed(None));
        assert!(writer.expected(path).unwrap().is_none());
        writer.observe_initial(Some(b"newer on disk"));
        assert!(writer.matches_observed(None));

        assert!(!writer.record_acknowledged(" { }\n".into()));
        let original = writer.expected(path).unwrap().unwrap();
        assert!(writer.matches_observed(Some(b" { }\n")));
        assert!(!writer.matches_observed(Some(b"{}")));
        assert!(writer.expected(Path::new("other.json")).is_err());
        writer.record_acknowledged("{}".into());
        assert_eq!(&*original, b" { }\n");
    }

    #[test]
    fn a_single_refusal_schedules_recovery_without_deferring_fresh_edits() {
        let mut writer = MainStatePublication::new("state.json".into());
        for now in [9_000., 9_001.] {
            let retry = writer.record_failure(now);
            assert_eq!(retry.delay_ms, 2_000);
            assert!(!retry.opened);
            assert!(writer.retry_delay_ms(now) <= 0.);
        }
        assert!(!writer.record_acknowledged("{}".into()));
        assert!(!writer.record_failure(10_000.).opened);
    }

    #[test]
    fn open_retry_keeps_retrying_at_the_cap_until_an_acknowledgement() {
        let mut writer = MainStatePublication::new("state.json".into());
        assert!(!writer.record_failure(9_000.).opened);
        assert!(!writer.record_failure(9_001.).opened);
        assert!(writer.retry_delay_ms(9_002.) <= 0.);
        let first = writer.record_failure(10_000.);
        assert!(first.opened);
        assert_eq!(first.delay_ms, 2_000);
        for early in [11_999., 11_999.9] {
            assert!((writer.retry_delay_ms(early) - 1.).abs() < f64::EPSILON);
        }
        assert!(writer.retry_delay_ms(12_000.) <= 0.);

        let mut now = 12_000.;
        for delay in [4_000, 8_000, 16_000, 32_000, 60_000, 60_000] {
            let next = writer.record_failure(now);
            assert!(!next.opened);
            assert_eq!(next.delay_ms, delay);
            assert!(writer.retry_delay_ms(now + f64::from(delay) - 1.) > 0.);
            now += f64::from(delay);
            assert!(writer.retry_delay_ms(now) <= 0.);
        }
        assert!(writer.record_acknowledged("{}".into()));
        assert!(!writer.record_failure(now).opened);
        assert!(writer.retry_delay_ms(now) <= 0.);
    }
}
