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
        deadline: OperationDeadline,
    ) -> Result<()> {
        let stopped = self.stop_for_live(operation, source, pins, &base, deadline);
        if let Err(error) = stopped {
            return DeploymentError::finalized(Err(error), base.close().map_err(refused));
        }
        let end = deadline.within(STOPPED);
        let snapshot = base.finish(end).map_err(refused)?;
        self.source_current(operation, false)?;
        operation.record("snapshot", &receipt(&snapshot))?;
        self.swap_scoped(operation, candidate, pins, deadline)
    }
    fn stop_for_live(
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
        deadline.check()?;
        operation.attempt("stop-attempt")?;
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
