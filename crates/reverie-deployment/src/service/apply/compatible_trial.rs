//! Admission for a release whose producer qualified rollback to this exact image.
use super::*;

const COMPATIBILITY: &str = "org.reverie.website.compatible-rollback";
const REFUSED: &str = "DEPLOYMENT_COMPATIBLE_TRIAL_REFUSED";

impl DeploymentService {
    pub(super) fn select_compatible_trial(&self, operation: &Operation) -> Result<()> {
        let source = model::image_id(model::string(&operation.plan.source, "Image")?)?;
        let candidate = model::image_id(model::string(&operation.plan.body, "Image")?)?;
        let image = self.engine.image(candidate)?;
        let declaration = &image["Config"]["Labels"][COMPATIBILITY];
        if declaration.is_null() {
            return require(!operation.compatible_trial()?, REFUSED);
        }
        require(
            image["Id"] == candidate
                && source != candidate
                && *declaration == format!("v1:{source}")
                && !model::model_container::moved(&operation.plan.source, &operation.plan.body)?
                && trial_restart_policy(&operation.plan.body).is_some()
                && operation.boot_rehearsed()?,
            REFUSED,
        )?;
        if !operation.compatible_trial()? {
            operation.record("compatible-trial", &operation.compatible_trial_receipt())?;
        }
        Ok(())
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
        require_recovery_candidate(operation, &current, &self.engine)?;
        let current = self.fence_trial_restart(operation, id, current)?;
        let epoch = model::string(&current["State"], "StartedAt")?;
        require(!epoch.is_empty(), REFUSED)?;
        self.verify_effect_pins(operation, pins)?;
        let receipt = json!({"id":id,"startedAt":epoch});
        operation.record("compatible-trial-stop-attempt", &receipt)?;
        self.engine.stop_compatible_trial(id)?;
        let stopped = self.trial_selection(operation, id)?;
        require_recovery_candidate(operation, &stopped, &self.engine)?;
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
        require_restart_disabled(operation, &observed, &self.engine)?;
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

fn require_restart_disabled(operation: &Operation, current: &Value, engine: &Engine) -> Result<()> {
    require(
        current["HostConfig"]["RestartPolicy"] == json!({"Name":"no","MaximumRetryCount":0}),
        "DEPLOYMENT_CANDIDATE_RESTART_POLICY_UNCONFIRMED",
    )?;
    let mut expected_policy = current.clone();
    expected_policy["HostConfig"]["RestartPolicy"] =
        operation.plan.body["HostConfig"]["RestartPolicy"].clone();
    operation.plan.candidate_matches(&expected_policy, engine)
}

pub(in crate::service) fn require_recovery_candidate(
    operation: &Operation,
    current: &Value,
    engine: &Engine,
) -> Result<()> {
    let id = operation.candidate()?;
    require(current["Id"] == id, REFUSED)?;
    if operation.trial_restart_disabled(&id)? {
        require_restart_disabled(operation, current, engine)
    } else {
        operation.plan.candidate_matches(current, engine)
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
