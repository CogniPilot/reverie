//! The running writer's acknowledged revision and pending ordinary saves.

mod disk;
mod launch;
mod schedule;
mod submission;
pub use disk::{DiskLaunch, StoppedRevision};
pub use submission::{LaunchWrite, MainStateTransfer, PublicationKind, Submission};
mod startup;
use schedule::Schedule;
pub use schedule::{SaveDecision, SaveWake};
pub(super) use startup::{InitialFile, StateStartup};
pub use startup::{MainStateImport, StateOrigin};

use super::SaveKind;
use crate::error::{Result, StoreError, StoreFault, need};
use reverie_contracts::js_json::{self, Object, ParseError, UniqueParseError, Value};
use reverie_contracts::provider_launch::LaunchHistory;
use std::{
    collections::BTreeSet,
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
    Unavailable,
    Missing,
    Present(Arc<[u8]>),
    Recovered {
        main: Option<Arc<[u8]>>,
        backup: Arc<[u8]>,
    },
}

pub(super) enum DecodeFailure {
    Malformed,
    Unsupported,
}

/// Both the running writer and the detached readers require one unambiguous
/// authority document. Only a syntactically broken primary may be repaired
/// from the backup. An unfamiliar shape or encoding is preserved as found.
pub(super) fn decode(bytes: &[u8]) -> std::result::Result<Object, DecodeFailure> {
    let wire = std::str::from_utf8(bytes).map_err(|_| DecodeFailure::Unsupported)?;
    match js_json::parse_unique(wire, super::MAX_DEPTH) {
        Ok(Value::Object(state)) => Ok(state),
        Err(UniqueParseError::Json(ParseError::Syntax)) => Err(DecodeFailure::Malformed),
        _ => Err(DecodeFailure::Unsupported),
    }
}

/// Every definite failure schedules a wake. Only repeated failures defer new saves.
#[must_use]
pub struct SaveRetry {
    pub wake: SaveWake,
    pub opened: bool,
}

#[derive(Default)]
struct RetryWindow {
    failures: u8,
    delay_ms: u32,
    until_ms: f64,
}

impl RetryWindow {
    fn record_failure(&mut self, now_ms: f64) -> (u32, bool) {
        self.failures = self.failures.saturating_add(1);
        if self.failures < FAILURES_BEFORE_BACKOFF {
            return (FIRST_RETRY_MS, false);
        }
        let opened = self.delay_ms == 0;
        self.delay_ms = (self.delay_ms * 2).clamp(FIRST_RETRY_MS, MAX_RETRY_MS);
        self.until_ms = now_ms + f64::from(self.delay_ms);
        (self.delay_ms, opened)
    }
}

/// A checked reconciliation can prove a different primary revision after an
/// uncertain write. It must still protect the backup used at startup.
pub(crate) enum CheckedBase<'a> {
    Observed,
    Reconcile(&'a StoppedRevision),
}

/// Snapshot both inputs when queuing the write. Neither transport can mix the
/// primary from one observation with a later backup rotation policy.
pub(crate) struct MainStateWrite {
    path: PathBuf,
    epoch: Arc<()>,
    main: Option<Arc<[u8]>>,
    backup: Option<Arc<[u8]>>,
}

impl MainStateWrite {
    fn kind(&self, ordinary: SaveKind) -> SaveKind {
        self.backup
            .as_ref()
            .map_or(ordinary, |bytes| SaveKind::Recovered(bytes.clone()))
    }

    pub(crate) fn save(&self, bytes: &[u8]) -> Result<()> {
        super::publish(
            &self.path,
            self.main.as_deref(),
            bytes,
            self.kind(SaveKind::Regular),
            || true,
        )
    }

    pub(crate) fn publish_checked(
        &self,
        bytes: &[u8],
        base: CheckedBase<'_>,
        current: impl FnOnce() -> bool,
    ) -> Result<()> {
        let publish = |expected: Option<&[u8]>| {
            super::publish(
                &self.path,
                expected,
                bytes,
                self.kind(SaveKind::Acknowledged),
                current,
            )
        };
        match base {
            CheckedBase::Observed => publish(self.main.as_deref()),
            CheckedBase::Reconcile(proof) => proof.reconcile(&self.epoch, bytes, publish),
        }
    }
}

/// Holds the original disk revision independently of the memory being saved.
pub struct MainStatePublication {
    path: PathBuf,
    // Retained across ordinary saves, replaced on a backup import.
    launch_owner: Arc<()>,
    denials: LaunchHistory,
    loaded_launches: BTreeSet<Vec<u16>>,
    epoch: Arc<()>,
    revision: ObservedRevision,
    retry: RetryWindow,
    schedule: Schedule,
    publications: submission::Publications,
}

impl MainStatePublication {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            launch_owner: Arc::new(()),
            denials: LaunchHistory::default(),
            loaded_launches: BTreeSet::new(),
            epoch: Arc::new(()),
            revision: ObservedRevision::Unobserved,
            retry: RetryWindow::default(),
            schedule: Schedule::default(),
            publications: submission::Publications::default(),
        }
    }

    pub(crate) fn prepare_write(&self, path: &Path) -> Result<MainStateWrite> {
        need(path == self.path, StoreFault::InvalidPath)?;
        let main = self.observed()?.cloned();
        let backup = match &self.revision {
            ObservedRevision::Recovered { backup, .. } => Some(backup.clone()),
            _ => None,
        };
        Ok(MainStateWrite {
            path: self.path.clone(),
            epoch: self.epoch.clone(),
            main,
            backup,
        })
    }

    fn observed(&self) -> Result<Option<&Arc<[u8]>>> {
        match &self.revision {
            ObservedRevision::Unobserved | ObservedRevision::Unavailable => {
                Err(StoreError::Refused(StoreFault::Changed))
            }
            ObservedRevision::Missing => Ok(None),
            ObservedRevision::Present(bytes) => Ok(Some(bytes)),
            ObservedRevision::Recovered { main, .. } => Ok(main.as_ref()),
        }
    }

    /// An unavailable initial read cannot prove vacancy or authorize recovery.
    #[must_use]
    fn matches_observed(&self, bytes: Option<&[u8]>) -> bool {
        self.observed()
            .is_ok_and(|revision| revision.map(AsRef::as_ref) == bytes)
    }

    /// Advance only after the transaction and its caller's post-write check succeed.
    fn advance(&mut self, bytes: Arc<[u8]>) -> bool {
        self.epoch = Arc::new(());
        self.revision = ObservedRevision::Present(bytes);
        self.schedule.accept();
        std::mem::take(&mut self.retry).delay_ms != 0
    }

    #[cfg(test)]
    pub(crate) fn record_acknowledged(&mut self, bytes: String) -> bool {
        self.advance(bytes.into_bytes().into())
    }

    pub fn record_failure(&mut self, now_ms: f64) -> SaveRetry {
        let (delay_ms, opened) = self.retry.record_failure(now_ms);
        SaveRetry {
            wake: self.schedule.retry(now_ms, delay_ms, self.retry.until_ms),
            opened,
        }
    }

    /// Use the same monotonic clock as record_failure. A timer may wake early.
    /// Re-arm it for the remaining whole milliseconds, rounded up.
    #[must_use]
    fn retry_delay_ms(&self, now_ms: f64) -> f64 {
        (self.retry.until_ms - now_ms)
            .clamp(0.0, f64::from(self.retry.delay_ms))
            .ceil()
    }

    pub fn reset_retry(&mut self, now_ms: f64) -> Option<SaveWake> {
        self.retry = RetryWindow::default();
        self.schedule.reset_retry(now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_remembers_absence_and_preserves_the_original_bytes() {
        let mut writer = MainStatePublication::new("state.json".into());
        let path = Path::new("state.json");
        assert!(writer.prepare_write(path).is_err());
        assert!(!writer.matches_observed(None));
        let empty =
            || StateStartup::read("{}", InitialFile::Missing, || InitialFile::Missing).unwrap();
        let mut invalid = MainStatePublication::new(path.into());
        let broken =
            StateStartup::read("{}", InitialFile::Present(Arc::from(&b"\xff"[..])), || {
                InitialFile::Missing
            })
            .unwrap();
        invalid.initialize(broken).unwrap();
        assert!(invalid.prepare_write(path).is_err());
        assert!(invalid.initialize(empty()).is_err());
        writer.initialize(empty()).unwrap();
        assert!(writer.matches_observed(None));
        assert!(writer.prepare_write(path).unwrap().main.is_none());
        let newer = StateStartup::read(
            "{}",
            InitialFile::Present(Arc::from(&b"{}"[..])),
            || unreachable!(),
        )
        .unwrap();
        assert!(writer.initialize(newer).is_err());
        assert!(writer.matches_observed(None));

        assert!(!writer.record_acknowledged(" { }\n".into()));
        let original = writer.prepare_write(path).unwrap().main.unwrap();
        assert!(writer.matches_observed(Some(b" { }\n")));
        assert!(!writer.matches_observed(Some(b"{}")));
        assert!(writer.prepare_write(Path::new("other.json")).is_err());
        writer.record_acknowledged("{}".into());
        assert_eq!(&*original, b" { }\n");
    }

    #[test]
    fn a_single_refusal_schedules_recovery_without_deferring_fresh_edits() {
        let mut writer = MainStatePublication::new("state.json".into());
        for now in [9_000., 9_001.] {
            let retry = writer.record_failure(now);
            assert!((retry.wake.delay_ms - 2_000.).abs() < f64::EPSILON);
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
        assert!((first.wake.delay_ms - 2_000.).abs() < f64::EPSILON);
        for early in [11_999., 11_999.9] {
            assert!((writer.retry_delay_ms(early) - 1.).abs() < f64::EPSILON);
        }
        assert!(writer.retry_delay_ms(12_000.) <= 0.);

        let mut now = 12_000.;
        for delay in [4_000, 8_000, 16_000, 32_000, 60_000, 60_000] {
            let next = writer.record_failure(now);
            assert!(!next.opened);
            assert!((next.wake.delay_ms - f64::from(delay)).abs() < f64::EPSILON);
            assert!(writer.retry_delay_ms(now + f64::from(delay) - 1.) > 0.);
            now += f64::from(delay);
            assert!(writer.retry_delay_ms(now) <= 0.);
        }
        assert!(writer.record_acknowledged("{}".into()));
        assert!(!writer.record_failure(now).opened);
        assert!(writer.retry_delay_ms(now) <= 0.);
    }
}
