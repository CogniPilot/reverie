//! The verified backup whose long part is taken while the office runs, so that
//! the office is stopped only to read what changed since and to swap.
use super::*;
use reverie_host::deployment_snapshot::{LiveBase, LiveSnapshot, Pending, SCOPE_NOTE};
#[cfg(test)]
mod tests;

/// The office is stopped only while this much or less is left to read.
const STOPPED_BYTES: u64 = 4 << 30;
const STOPPED_ENTRIES: u64 = 4000;
/// What is left after the stop is small. A read that takes longer than this
/// refuses, and the original office is started again.
const STOPPED: Duration = Duration::from_secs(240);
const REFUSED: &str = "DEPLOYMENT_LIVE_BACKUP_REFUSED";

#[derive(Clone, Copy)]
pub(super) enum Cutover {
    Ordinary(OperationDeadline),
    Budget(NonZeroU32),
}
impl Cutover {
    fn preflight(self) -> OperationDeadline {
        match self {
            Self::Ordinary(deadline) => deadline,
            Self::Budget(_) => OperationDeadline::Ordinary,
        }
    }
}

struct CutoverWindow {
    forward_end: Instant,
    recovery_end: Instant,
}
impl CutoverWindow {
    fn from_budget(start: Instant, seconds: NonZeroU32) -> Self {
        let budget = Duration::from_secs(u64::from(seconds.get()));
        // Reserve the last third of the original window for recovery.
        Self {
            forward_end: start + (budget - budget / 3),
            recovery_end: start + budget,
        }
    }
}

fn refused(error: reverie_host::deployment_snapshot::SnapshotError) -> DeploymentError {
    DeploymentError::snapshot(REFUSED, error)
}
fn admitted(pending: Pending) -> Result<()> {
    if pending.bytes <= STOPPED_BYTES && pending.entries <= STOPPED_ENTRIES {
        return Ok(());
    }
    Err(
        DeploymentError::new("DEPLOYMENT_LIVE_BACKUP_UNSETTLED").with_detail(json!({
            "pendingBytes":pending.bytes,"pendingEntries":pending.entries,
            "maximumBytes":STOPPED_BYTES,"maximumEntries":STOPPED_ENTRIES})),
    )
}
impl DeploymentService {
    /// Archive, extract and verify the running console. The office is not
    /// touched; a refusal here leaves it running.
    pub(super) fn live_base(
        &self,
        operation: &Operation,
        source_root: &Path,
        rehearsal: &RehearsalRoot,
        deadline: OperationDeadline,
    ) -> Result<LiveBase> {
        LiveBase::capture(
            &snapshot_tools()?,
            source_root,
            &operation.directory.join("snapshot"),
            rehearsal,
            deadline.live(),
        )
        .map_err(refused)
    }
    /// Stop the office, read what changed and swap. Everything that can refuse
    /// while the office runs has been asked again just before the stop.
    pub(super) fn finish_live(
        &self,
        operation: &Operation,
        source: &Value,
        candidate: &str,
        pins: &crate::pins::Pins,
        base: LiveBase,
        cutover: Cutover,
    ) -> Result<()> {
        let preflight = self.check_live_stop(operation, source, pins, &base, cutover.preflight());
        if let Err(error) = preflight {
            return DeploymentError::finalized(Err(error), base.close().map_err(refused));
        }
        match cutover {
            Cutover::Ordinary(deadline) => {
                self.apply_live_delta(operation, source, candidate, pins, base, deadline)
            }
            Cutover::Budget(seconds) => {
                let mut base = Some(base);
                let result = self.apply_bounded_live(
                    operation,
                    pins,
                    CutoverWindow::from_budget(Instant::now(), seconds),
                    |deadline| {
                        self.apply_live_delta(
                            operation,
                            source,
                            candidate,
                            pins,
                            base.take().expect("one live snapshot"),
                            deadline,
                        )
                    },
                );
                if let Some(base) = base {
                    return DeploymentError::finalized(result, base.close().map_err(refused));
                }
                result
            }
        }
    }
    fn apply_bounded_live(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        window: CutoverWindow,
        apply: impl FnOnce(OperationDeadline) -> Result<()>,
    ) -> Result<()> {
        let stopped_before = operation.exists("stop-attempt");
        let result = self.engine.within_cutover(window.forward_end, || {
            apply(OperationDeadline::Initial(window.forward_end))
        });
        self.engine.within_cutover(window.recovery_end, || {
            self.restoring_source(operation, pins, stopped_before, result)
        })
    }
    fn apply_live_delta(
        &self,
        operation: &Operation,
        source: &Value,
        candidate: &str,
        pins: &crate::pins::Pins,
        base: LiveBase,
        deadline: OperationDeadline,
    ) -> Result<()> {
        let stopped = self.stop_for_live(operation, source, pins, deadline);
        if let Err(error) = stopped {
            return DeploymentError::finalized(Err(error), base.close().map_err(refused));
        }
        let end = deadline.within(STOPPED);
        let snapshot = base.finish(end).map_err(refused)?;
        self.source_current(operation, false)?;
        operation.record("snapshot", &receipt(&snapshot))?;
        self.swap_scoped(operation, candidate, pins, deadline)
    }
    fn check_live_stop(
        &self,
        operation: &Operation,
        source: &Value,
        pins: &crate::pins::Pins,
        base: &LiveBase,
        deadline: OperationDeadline,
    ) -> Result<()> {
        self.source_current(operation, true)?;
        pins.running_mounts(source)?;
        self.refuse_shared_writers(source)?;
        self.check_candidate_data(operation)?;
        self.verify_effect_pins(operation, pins)?;
        admitted(base.pending(deadline.snapshot()).map_err(refused)?)?;
        deadline.check()
    }
    fn stop_for_live(
        &self,
        operation: &Operation,
        source: &Value,
        pins: &crate::pins::Pins,
        deadline: OperationDeadline,
    ) -> Result<()> {
        deadline.check()?;
        operation.attempt("stop-attempt")?;
        deadline.check()?;
        self.engine.stop(model::string(source, "Id")?)?;
        self.source_current(operation, false)?;
        self.verify_effect_pins(operation, pins)
    }
}
fn receipt(snapshot: &LiveSnapshot) -> Value {
    json!({"mode":"live-base","archive":snapshot.base,"sha256":snapshot.base_sha256,
        "delta":snapshot.delta,"deltaSHA256":snapshot.delta_sha256,
        "removed":snapshot.removed,"removedSHA256":snapshot.removed_sha256,
        "entries":snapshot.entries,"regularBytes":snapshot.regular_bytes,
        "readAfterStop":snapshot.read_after_stop,"scope":SCOPE_NOTE,
        "manifestSHA256":snapshot.manifest_sha256})
}
