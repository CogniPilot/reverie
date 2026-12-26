//! The verified backup whose long part is taken while the office runs, so that
//! the office is stopped only to read what changed since and to swap.
use super::*;
use reverie_host::deployment_snapshot::{LiveBase, LiveSnapshot, Pending, SCOPE_NOTE};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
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

/// The worker owns only the backup handles. It cannot issue Docker or journal
/// effects. The controller can restore service without waiting for blocked I/O.
struct StoppedDelta {
    begin: Sender<Instant>,
    completed: Receiver<Result<LiveSnapshot>>,
}
impl StoppedDelta {
    fn prepare(base: LiveBase) -> Result<Self> {
        Self::spawn(move |end| match end {
            Some(end) => base.finish(end).map_err(refused),
            None => {
                base.close().map_err(refused)?;
                Err(DeploymentError::new(
                    "DEPLOYMENT_CUTOVER_DELTA_NOT_REQUESTED",
                ))
            }
        })
    }

    fn spawn(
        work: impl FnOnce(Option<Instant>) -> Result<LiveSnapshot> + Send + 'static,
    ) -> Result<Self> {
        let (begin, requested) = mpsc::channel();
        let (finished, completed) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("reverie-stopped-delta".into())
            .spawn(move || {
                let result = work(requested.recv().ok());
                let _ = finished.send(result);
            })?;
        Ok(Self { begin, completed })
    }

    fn finish(self, end: Instant) -> Result<LiveSnapshot> {
        const EXPIRED: &str = "DEPLOYMENT_CUTOVER_DELTA_DEADLINE";
        const UNCONFIRMED: &str = "DEPLOYMENT_CUTOVER_DELTA_UNCONFIRMED";
        require(Instant::now() < end, EXPIRED)?;
        self.begin
            .send(end)
            .map_err(|_| DeploymentError::new(UNCONFIRMED))?;
        let result = self
            .completed
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .map_err(|error| {
                DeploymentError::new(match error {
                    RecvTimeoutError::Timeout => EXPIRED,
                    RecvTimeoutError::Disconnected => UNCONFIRMED,
                })
            })?;
        require(Instant::now() < end, EXPIRED)?;
        result
    }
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
        archive: LiveArchivePlacement,
        deadline: OperationDeadline,
    ) -> Result<LiveBase> {
        let tools = snapshot_tools()?;
        let end = deadline.live();
        match archive {
            LiveArchivePlacement::Operation => LiveBase::capture(
                &tools,
                source_root,
                &operation.directory.join("snapshot"),
                rehearsal,
                end,
            ),
            LiveArchivePlacement::RehearsalDisk => {
                LiveBase::capture_on_rehearsal_disk(&tools, source_root, rehearsal, end)
            }
        }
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
                operation.attempt("bounded-delta-work")?;
                let delta = StoppedDelta::prepare(base)?;
                self.apply_bounded_live(
                    operation,
                    pins,
                    CutoverWindow::from_budget(Instant::now(), seconds),
                    move |deadline| {
                        self.stop_for_live(operation, source, pins, deadline)?;
                        let snapshot = delta.finish(deadline.within(STOPPED))?;
                        operation.record("bounded-delta-settled", &json!({"closed":true}))?;
                        self.finish_live_swap(operation, candidate, pins, &snapshot, deadline)
                    },
                )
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
        operation.record("bounded-cutover", &json!({"version":1}))?;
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
        self.finish_live_swap(operation, candidate, pins, &snapshot, deadline)
    }
    fn finish_live_swap(
        &self,
        operation: &Operation,
        candidate: &str,
        pins: &crate::pins::Pins,
        snapshot: &LiveSnapshot,
        deadline: OperationDeadline,
    ) -> Result<()> {
        self.source_current(operation, false)?;
        deadline.check()?;
        operation.record("snapshot", &receipt(snapshot))?;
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
        let source_id = model::string(source, "Id")?;
        self.engine.stop(source_id)?;
        operation.record("stop-acknowledged", &json!({"id":source_id}))?;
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
