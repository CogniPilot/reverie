//! Record an original office that is already back, with no Docker effect.
//!
//! An update stuck at its stop (the Engine restarted under it, say) leaves the
//! original office stopped and the candidate never started. When the office
//! has since been started again by someone else (`docker start`, a host
//! restart policy), there is nothing left to do but to record it: `rollback`
//! then issues no request that changes a container and journals `restored`
//! with `observedExternalStart`, the new process and its start time.
//!
//! It does so only after observing, twice, around the one-attempt latch:
//! the journal shows the stop and nothing after it; the candidate is still
//! `created`, under its own temporary name, and matches the plan; the office
//! is the planned container under its own name, with the planned image,
//! configuration and mounts, running, answering its readiness check and
//! showing the planned process tree; every bind is the one of the preview
//! (the Engine socket may be re-anchored, see `pins::socket`); every
//! user-defined network is unchanged (the default bridge may be recreated,
//! see `networks::restart`); and the model container of a newer office that
//! held the GPU is absent or stopped.
use super::*;

const LIFECYCLE: &str = "DEPLOYMENT_EXTERNAL_START_LIFECYCLE_UNCONFIRMED";

/// The original office runs under its own name as another process than the
/// one frozen at preview: this tool did not start it.
pub(super) fn observed(operation: &Operation, source: &Value) -> bool {
    let planned = &operation.plan.source["State"];
    source["Name"] == format!("/{}", operation.plan.container)
        && source["State"]["Running"] == true
        && (source["State"]["Pid"] != planned["Pid"]
            || source["State"]["StartedAt"] != planned["StartedAt"])
}

/// Stopped by this operation and touched by nothing after the stop, except,
/// when `latched`, by the observation-only latch of an earlier call.
fn stuck_at_stop(operation: &Operation, latched: bool) -> Result<()> {
    operation.prepared()?;
    require(operation.record_present("stop-attempt")?, LIFECYCLE)?;
    require(
        operation.record_present("rollback-attempt")? == latched,
        LIFECYCLE,
    )?;
    for marker in [
        "old-rename-attempt",
        "old-renamed",
        "new-rename-attempt",
        "new-renamed",
        "start-attempt",
        "started",
        "ready",
        "restored",
        "successor-attempt",
        "superseded",
    ] {
        require(!operation.record_present(marker)?, LIFECYCLE)?;
    }
    Ok(())
}

/// The running process of the original office, as observed.
#[derive(PartialEq)]
struct Epoch {
    pid: u64,
    started_at: String,
}
impl Epoch {
    fn of(source: &Value) -> Result<Self> {
        Ok(Self {
            pid: source["State"]["Pid"]
                .as_u64()
                .filter(|pid| *pid > 0)
                .ok_or_else(|| DeploymentError::new("DEPLOYMENT_PROCESS_UNKNOWN"))?,
            started_at: model::string(&source["State"], "StartedAt")?.to_owned(),
        })
    }
}

impl DeploymentService {
    pub(super) fn record_external_start(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
    ) -> Result<DeploymentStatus> {
        stuck_at_stop(operation, false)?;
        let candidate = &operation.candidate()?;
        let epoch = self.external_start_current(operation, pins, candidate)?;
        stuck_at_stop(operation, false)?;
        // The one-attempt latch, held before the receipt: no later rollback of
        // this operation issues an effect.
        operation.record(
            "rollback-attempt",
            &json!({"state":"OBSERVATION_ONLY_NO_NATIVE_EFFECTS","observedExternalStart":true}),
        )?;
        self.publish_external_start(operation, pins, candidate, &epoch)
    }

    /// The second round after a latch that an interrupted earlier call left:
    /// the same checks again, from the start, and the same receipt.
    pub(super) fn finish_external_start(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
    ) -> Result<DeploymentStatus> {
        stuck_at_stop(operation, true)?;
        let candidate = &operation.candidate()?;
        let epoch = self.external_start_current(operation, pins, candidate)?;
        stuck_at_stop(operation, true)?;
        self.publish_external_start(operation, pins, candidate, &epoch)
    }

    fn publish_external_start(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        candidate: &str,
        epoch: &Epoch,
    ) -> Result<DeploymentStatus> {
        require(
            self.external_start_current(operation, pins, candidate)? == *epoch,
            "DEPLOYMENT_SOURCE_EPOCH_CHANGED",
        )?;
        operation.record(
            "restored",
            &json!({"containerId":operation.plan.source["Id"],"dataRestored":false,
            "retainedCandidate":candidate,"brokerChanged":false,"observedExternalStart":true,
            "observedPid":epoch.pid,"observedStartedAt":epoch.started_at}),
        )?;
        operation.status()
    }

    fn external_start_current(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        candidate: &str,
    ) -> Result<Epoch> {
        self.claimed(operation)?;
        let source_id = model::string(&operation.plan.source, "Id")?;
        let source = self.engine.container(source_id)?;
        let epoch = self.external_source_ready(operation, pins, &source)?;
        self.require_untouched_candidate(operation, candidate)?;
        self.require_model_container_idle(operation)?;
        let after = self.engine.container(source_id)?;
        self.restored_source_selection(operation, &after)?;
        require(
            observed(operation, &after) && Epoch::of(&after)? == epoch,
            "DEPLOYMENT_SOURCE_EPOCH_CHANGED",
        )?;
        pins.running_mounts(&after)?;
        self.claimed(operation)?;
        Ok(epoch)
    }

    /// The planned container, under its own name, running and ready.
    fn external_source_ready(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        source: &Value,
    ) -> Result<Epoch> {
        self.restored_source_selection(operation, source)?;
        require(
            observed(operation, source)
                && source["State"]["Paused"] == false
                && source["State"]["Restarting"] == false
                && source["State"]["Dead"] == false,
            "DEPLOYMENT_SOURCE_STATE_CHANGED",
        )?;
        let epoch = Epoch::of(source)?;
        model::port_binding(source, self.installation.port)?;
        pins.running_mounts(source)?;
        self.process_tree(
            model::string(source, "Id")?,
            model::uses_front(&operation.plan.source["Config"])?,
        )?;
        require(
            apply::status_responds_scoped(
                self.installation.port,
                self.engine
                    .deadline()
                    .map_or(OperationDeadline::Ordinary, OperationDeadline::Initial),
            ),
            "DEPLOYMENT_READINESS_UNCONFIRMED",
        )?;
        self.verify_effect_pins(operation, pins)?;
        Ok(epoch)
    }

    /// The candidate has provably never run and still matches the plan.
    fn require_untouched_candidate(&self, operation: &Operation, candidate: &str) -> Result<()> {
        let current = self.engine.container(candidate)?;
        operation.plan.candidate_matches(&current, &self.engine)?;
        require(
            current["Name"] == format!("/{}", temporary_name(operation, "candidate"))
                && current["State"]["Status"] == "created"
                && current["State"]["Running"] == false
                && current["State"]["Pid"] == 0,
            "DEPLOYMENT_CANDIDATE_ALREADY_STARTED",
        )
    }
}

#[cfg(test)]
mod tests;
