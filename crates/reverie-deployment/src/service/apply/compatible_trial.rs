//! Admission for a release whose producer qualified rollback to this exact image.
use super::*;

pub(in crate::service) const COMPATIBILITY: &str = "org.reverie.website.compatible-rollback";
const REFUSED: &str = "DEPLOYMENT_COMPATIBLE_TRIAL_REFUSED";

impl DeploymentService {
    pub(in crate::service) fn compatible_trial_body(
        &self,
        operation: &Operation,
    ) -> Result<Option<Value>> {
        if !self.compatible_pair(operation)? {
            require(
                !model::employee_trial(&operation.plan.body, &operation.plan.operation)?,
                REFUSED,
            )?;
            return Ok(None);
        }
        let mut body = operation.plan.body.clone();
        if trial_restart_policy(&body) == Some("no") {
            return Ok(None);
        }
        if !operation.trial_created_without_restart()? {
            operation.record(
                "trial-create-without-restart",
                &operation.compatible_trial_receipt(),
            )?;
        }
        body["HostConfig"]["RestartPolicy"] = Operation::restart_disabled();
        Ok(Some(body))
    }

    pub(super) fn select_compatible_trial(&self, operation: &Operation) -> Result<()> {
        if !self.compatible_pair(operation)? {
            return require(
                !operation.compatible_trial()?
                    && !model::employee_trial(&operation.plan.body, &operation.plan.operation)?,
                REFUSED,
            );
        }
        require(
            operation.boot_rehearsed()?
                && (trial_restart_policy(&operation.plan.body) == Some("no")
                    || operation.trial_created_without_restart()?),
            REFUSED,
        )?;
        if !operation.compatible_trial()? {
            operation.record("compatible-trial", &operation.compatible_trial_receipt())?;
        }
        Ok(())
    }

    fn compatible_pair(&self, operation: &Operation) -> Result<bool> {
        let source = model::image_id(model::string(&operation.plan.source, "Image")?)?;
        let candidate = model::image_id(model::string(&operation.plan.body, "Image")?)?;
        let image = self.engine.image(candidate)?;
        let declaration = &image["Config"]["Labels"][COMPATIBILITY];
        if declaration.is_null() {
            return Ok(false);
        }
        require(
            image["Id"] == candidate
                && source != candidate
                && *declaration == format!("v1:{source}")
                && !model::model_container::moved(&operation.plan.source, &operation.plan.body)?
                && trial_restart_policy(&operation.plan.body).is_some(),
            REFUSED,
        )?;
        Ok(true)
    }

    pub(super) fn promote_ready_trial_restart(
        &self,
        operation: &Operation,
        id: &str,
        pins: &crate::pins::Pins,
        ready: &Value,
    ) -> Result<()> {
        if !operation.trial_created_without_restart()? {
            return Ok(());
        }
        require(operation.compatible_trial()?, REFUSED)?;
        self.verify_effect_pins(operation, pins)?;
        let epoch = model::string(&ready["State"], "StartedAt")?;
        require(
            !epoch.is_empty(),
            "DEPLOYMENT_READY_CANDIDATE_EPOCH_CHANGED",
        )?;
        let receipt = json!({"id":id,"startedAt":epoch});
        operation.record("trial-readiness-observed", &receipt)?;
        operation.record("trial-restart-promote-attempt", &receipt)?;
        let response = self.engine.promote_trial_restart(id);
        let outcome = match &response {
            Ok(true) => "updated",
            Ok(false) => "stopped",
            Err(error) if error.code() == "DEPLOYMENT_OPERATION_DEADLINE" => "unsent",
            Err(_) => return response.map(|_| ()),
        };
        // Record the authenticated reply or the pre-dispatch refusal before
        // asking the Engine for a separate process observation.
        operation.record(
            "trial-restart-promotion-settled",
            &json!({"id":id,"startedAt":epoch,"outcome":outcome}),
        )?;
        let changed = response?;
        let current = self.trial_selection(operation, id)?;
        if changed {
            operation.plan.candidate_matches(&current, &self.engine)?;
            require(
                current["State"]["Running"] == true
                    && current["State"]["Pid"] == ready["State"]["Pid"]
                    && current["State"]["StartedAt"] == epoch,
                "DEPLOYMENT_READY_CANDIDATE_EPOCH_CHANGED",
            )?;
        } else {
            operation.candidate_matches_without_restart(&current, &self.engine)?;
            require_trial_stopped(&current, epoch)?;
        }
        self.verify_effect_pins(operation, pins)?;
        require(changed, "DEPLOYMENT_WEBSITE_EXITED")
    }

    pub(super) fn stop_failed_compatible_trial(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        id: &str,
    ) -> Result<()> {
        self.verify_effect_pins(operation, pins)?;
        self.source_current(operation, false)?;
        let current = self.trial_selection(operation, id)?;
        operation.candidate_matches(&current, &self.engine)?;
        let current = self.fence_trial_restart(operation, id, current)?;
        let epoch = model::string(&current["State"], "StartedAt")?;
        require(!epoch.is_empty(), REFUSED)?;
        self.verify_effect_pins(operation, pins)?;
        let receipt = json!({"id":id,"startedAt":epoch});
        operation.record("compatible-trial-stop-attempt", &receipt)?;
        self.engine.stop_compatible_trial(id)?;
        let stopped = self.trial_selection(operation, id)?;
        operation.candidate_matches(&stopped, &self.engine)?;
        require_trial_stopped(&stopped, epoch)?;
        operation.record("compatible-trial-stopped", &receipt)?;
        self.verify_effect_pins(operation, pins)
    }

    fn fence_trial_restart(
        &self,
        operation: &Operation,
        id: &str,
        current: Value,
    ) -> Result<Value> {
        match trial_restart_policy(&current) {
            Some("no") => return Ok(current),
            Some("unless-stopped") => {}
            _ => return Err(DeploymentError::new(REFUSED)),
        }
        let receipt = json!({"id":id});
        operation.record("trial-restart-disable-attempt", &receipt)?;
        self.engine.disable_trial_restart(id)?;
        let observed = self.trial_selection(operation, id)?;
        operation.candidate_matches_without_restart(&observed, &self.engine)?;
        operation.record("trial-restart-disabled", &receipt)?;
        Ok(observed)
    }

    fn trial_selection(&self, operation: &Operation, id: &str) -> Result<Value> {
        let candidate = self.engine.container(id)?;
        require(
            candidate["Id"] == id
                && candidate["Name"] == format!("/{}", operation.plan.container)
                && candidate["State"]["Paused"] == false
                && candidate["State"]["Dead"] == false,
            REFUSED,
        )?;
        Ok(candidate)
    }
}

fn trial_restart_policy(container: &Value) -> Option<&str> {
    match container["HostConfig"]["RestartPolicy"]["Name"].as_str()? {
        policy @ ("no" | "unless-stopped") => Some(policy),
        _ => None,
    }
}

pub(in crate::service) fn require_trial_stopped(container: &Value, epoch: &str) -> Result<()> {
    let state = &container["State"];
    require(
        trial_restart_policy(container) == Some("no")
            && state["Running"] == false
            && state["Pid"] == 0
            && state["StartedAt"] == epoch
            && state["Restarting"] == false
            && state["Paused"] == false
            && state["Dead"] == false
            && state["Status"] == "exited",
        "DEPLOYMENT_CANDIDATE_STOP_UNCONFIRMED",
    )
}
