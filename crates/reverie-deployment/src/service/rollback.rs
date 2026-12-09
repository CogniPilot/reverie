use super::*;
mod external_start;
mod missing_candidate;
mod model_container;
#[cfg(test)]
pub(super) mod network_tests;
impl DeploymentService {
    /// Restore only the exact retained old container. This never restores data,
    /// reconfigures the broker, deletes a container or invents a release receipt.
    /// An Engine restart since preview is accepted as `recovery` describes.
    /// An original office already running again under its own name, started
    /// by someone else while the update was stuck at its stop, is recorded as
    /// restored without any Docker effect (`external_start`).
    pub fn rollback(&self, id: &str) -> Result<DeploymentStatus> {
        let operation = self.effect_operation(id)?;
        operation.require_settled_forward()?;
        self.settle_boot_for_rollback(&operation)?;
        self.recovery_rollback(&operation)
    }
    /// After the one rollback attempt, no effect is ever repeated. A later
    /// call only observes: when the original console is running under its
    /// own name and ready, with the candidate stopped, it records that.
    fn confirm_restored(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
    ) -> Result<DeploymentStatus> {
        const LATCHED: &str = "DEPLOYMENT_ROLLBACK_ALREADY_ATTEMPTED";
        require(!operation.record_present("restored")?, LATCHED)?;
        if operation.latched_external_start()? {
            return self.finish_external_start(operation, pins);
        }
        let source_id = model::string(&operation.plan.source, "Id")?;
        let source = self.engine.container(source_id)?;
        self.restored_source_selection(operation, &source)?;
        let candidate = operation.candidate()?;
        let current = self.engine.container(&candidate)?;
        operation.plan.candidate_matches(&current, &self.engine)?;
        if let Some(epoch) = operation.compatible_trial_stopped(&candidate)? {
            super::apply::compatible_trial::require_trial_stopped(&current, &epoch)?;
        }
        require(
            source["Name"] == format!("/{}", operation.plan.container)
                && source["State"]["Running"] == true
                && current["State"]["Running"] == false
                && current["State"]["Pid"] == 0,
            LATCHED,
        )?;
        self.await_ready(
            source_id,
            model::uses_front(&operation.plan.source["Config"])?,
        )?;
        let restored = self.engine.container(source_id)?;
        self.publish_restored(operation, &candidate, &restored, pins)
    }
    pub(in crate::service) fn rollback_pinned(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
    ) -> Result<DeploymentStatus> {
        self.claimed(operation)?;
        let source_front = model::uses_front(&operation.plan.source["Config"])?;
        if operation.record_present("prestop-rollback")? {
            return self.close_before_stop(operation, pins, source_front);
        }
        if operation.record_present("rollback-attempt")? {
            return self.confirm_restored(operation, pins);
        }
        if operation.boot_check_closed()? && !operation.record_present("stop-attempt")? {
            return self.close_before_stop(operation, pins, source_front);
        }
        let source_id = model::string(&operation.plan.source, "Id")?;
        let source = self.engine.container(source_id)?;
        if external_start::observed(operation, &source) {
            return self.record_external_start(operation, pins);
        }
        self.original_source_selection(operation, &source)?;
        let candidate = operation.candidate()?;
        let trial_epoch = operation.compatible_trial_stopped(&candidate)?;
        let Some(current) = self.engine.container_or_absent(&candidate)? else {
            require(
                trial_epoch.is_none(),
                "DEPLOYMENT_CANDIDATE_STOP_UNCONFIRMED",
            )?;
            return self.rollback_missing_candidate(operation, pins, &candidate);
        };
        operation.plan.candidate_matches(&current, &self.engine)?;
        if let Some(epoch) = &trial_epoch {
            super::apply::compatible_trial::require_trial_stopped(&current, epoch)?;
        }
        let original_name = format!("/{}", operation.plan.container);
        let backup_name = format!("/{}", temporary_name(operation, "before-front"));
        let candidate_name = format!("/{}", temporary_name(operation, "candidate"));
        require(
            source["Name"] == original_name || source["Name"] == backup_name,
            "DEPLOYMENT_SOURCE_NAME_CHANGED",
        )?;
        require(
            current["Name"] == original_name || current["Name"] == candidate_name,
            "DEPLOYMENT_CANDIDATE_NAME_CHANGED",
        )?;
        // A refusal that is already visible must not use up the one attempt.
        self.verify_effect_pins(operation, pins)?;
        operation.attempt("rollback-attempt")?;
        self.verify_effect_pins(operation, pins)?;
        if current["State"]["Running"] == true {
            self.engine.stop(&candidate)?;
        }
        let stopped = self.engine.container(&candidate)?;
        if let Some(epoch) = &trial_epoch {
            super::apply::compatible_trial::require_trial_stopped(&stopped, epoch)?;
        }
        require(
            stopped["State"]["Running"] == false && stopped["State"]["Pid"] == 0,
            "DEPLOYMENT_CANDIDATE_STOP_UNCONFIRMED",
        )?;
        if stopped["Name"] == format!("/{}", operation.plan.container) {
            self.engine
                .rename(&candidate, &temporary_name(operation, "failed-front"))?;
        }
        let source = self.engine.container(source_id)?;
        self.original_source_selection(operation, &source)?;
        require(
            source["State"]["Paused"] == false
                && source["State"]["Restarting"] == false
                && source["State"]["Dead"] == false,
            "DEPLOYMENT_SOURCE_CHANGED",
        )?;
        require(
            source["State"]["Running"] == false && source["State"]["Pid"] == 0
                || source["State"]["Running"] == true
                    && source["State"]["Pid"] == operation.plan.source["State"]["Pid"]
                    && source["State"]["StartedAt"] == operation.plan.source["State"]["StartedAt"],
            "DEPLOYMENT_SOURCE_EPOCH_CHANGED",
        )?;
        self.verify_effect_pins(operation, pins)?;
        if source["Name"] != format!("/{}", operation.plan.container) {
            require(
                source["Name"] == format!("/{}", temporary_name(operation, "before-front")),
                "DEPLOYMENT_SOURCE_NAME_CHANGED",
            )?;
            self.engine.rename(source_id, &operation.plan.container)?;
        }
        self.stop_model_container(operation);
        self.recheck_stopped_trial(operation, &candidate, trial_epoch.as_deref())?;
        if source["State"]["Running"] == false {
            self.engine.start(source_id)?;
        }
        self.await_ready(source_id, source_front)?;
        let restored = self.engine.container(source_id)?;
        self.publish_restored(operation, &candidate, &restored, pins)
    }
    fn close_before_stop(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        source_front: bool,
    ) -> Result<DeploymentStatus> {
        require(
            operation.boot_check_closed()?,
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        for later in [
            "stop-attempt",
            "old-rename-attempt",
            "new-rename-attempt",
            "start-attempt",
            "ready",
            "restored",
        ] {
            require(
                !operation.record_present(later)?,
                "DEPLOYMENT_SWAP_ALREADY_ATTEMPTED",
            )?;
        }
        let source = self.source_current(operation, true)?;
        let candidate = operation.candidate()?;
        self.untouched_candidate(operation, &candidate)?;
        self.await_ready(model::string(&source, "Id")?, source_front)?;
        self.verify_effect_pins(operation, pins)?;
        let selection = json!({"source":source["Id"],"candidate":candidate});
        if !operation.boot_effect_recorded("prestop-rollback", &selection)? {
            operation.record("prestop-rollback", &selection)?;
        }
        self.untouched_candidate(operation, &candidate)?;
        if !operation.record_present("rollback-attempt")? {
            operation.attempt("rollback-attempt")?;
        }
        self.publish_restored(
            operation,
            &candidate,
            &self.source_current(operation, true)?,
            pins,
        )
    }

    fn untouched_candidate(&self, operation: &Operation, candidate: &str) -> Result<()> {
        let prepared = self.engine.container(candidate)?;
        operation.plan.candidate_matches(&prepared, &self.engine)?;
        require(
            prepared["Id"] == candidate
                && prepared["State"]["Status"] == "created"
                && prepared["State"]["Running"] == false
                && prepared["Name"] == format!("/{}", temporary_name(operation, "candidate")),
            "DEPLOYMENT_CANDIDATE_NOT_SLEEPING",
        )
    }

    fn publish_restored(
        &self,
        operation: &Operation,
        candidate: &str,
        restored: &Value,
        pins: &crate::pins::Pins,
    ) -> Result<DeploymentStatus> {
        let trial = operation.compatible_trial_stopped(candidate)?;
        self.recheck_stopped_trial(operation, candidate, trial.as_deref())?;
        self.restored_source_selection(operation, restored)?;
        require(
            restored["Name"] == format!("/{}", operation.plan.container)
                && restored["State"]["Running"] == true,
            "DEPLOYMENT_SOURCE_CHANGED",
        )?;
        pins.running_mounts(restored)?;
        self.verify_effect_pins(operation, pins)?;
        operation.record(
            "restored",
            &json!({"containerId":operation.plan.source["Id"],"dataRestored":false,
            "retainedCandidate":candidate,"brokerChanged":false}),
        )?;
        operation.status()
    }

    fn recheck_stopped_trial(
        &self,
        operation: &Operation,
        candidate: &str,
        epoch: Option<&str>,
    ) -> Result<()> {
        if let Some(epoch) = epoch {
            let current = self.engine.container(candidate)?;
            operation.plan.candidate_matches(&current, &self.engine)?;
            super::apply::compatible_trial::require_trial_stopped(&current, epoch)?;
        }
        Ok(())
    }
}
