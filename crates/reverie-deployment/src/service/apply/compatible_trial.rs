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
        let current = self.require_compatible_selection(operation, id)?;
        let policy = trial_restart_policy(&current).ok_or_else(|| DeploymentError::new(REFUSED))?;
        let epoch = model::string(&current["State"], "StartedAt")?;
        require(!epoch.is_empty(), REFUSED)?;
        let receipt = json!({"id":id,"startedAt":epoch});
        operation.record("compatible-trial-stop-attempt", &receipt)?;
        self.engine.stop_compatible_trial(id, policy == "no")?;
        let stopped = self.require_compatible_selection(operation, id)?;
        require_trial_stopped(&stopped, epoch)?;
        operation.record("compatible-trial-stopped", &receipt)?;
        self.verify_effect_pins(operation, pins)
    }

    fn require_compatible_selection(&self, operation: &Operation, id: &str) -> Result<Value> {
        let candidate = self.engine.container(id)?;
        require(
            candidate["Id"] == id
                && candidate["Name"] == format!("/{}", operation.plan.container)
                && candidate["State"]["Paused"] == false
                && candidate["State"]["Dead"] == false,
            REFUSED,
        )?;
        operation.plan.candidate_matches(&candidate, &self.engine)?;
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
        trial_restart_policy(container).is_some()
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
