use super::*;
use crate::engine::Engine;
use crate::installation::{exclusive_json, private, read_bounded};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};
mod claim;
mod diagnostic;
mod invalid_create;
pub(crate) use invalid_create::PROOF as INVALID_CREATE_PROOF;
mod retention;
pub(crate) use retention::RecordedRoot;
#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize)]
pub(super) struct Plan {
    pub(super) version: u32,
    pub(super) operation: String,
    pub(super) container: String,
    pub(super) installation_revision: String,
    pub(super) source: Value,
    pub(super) body: Value,
    pub(super) preview: DeploymentPreview,
    pub(super) bind_identities: Vec<crate::pins::Identity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) network_topology: Option<crate::networks::Topology>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) live_account_writers: Option<crate::live_accounts::Inventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) claim_adoption: Option<crate::adoption::Selection>,
}
pub(super) struct Operation {
    pub(super) directory: PathBuf,
    pub(super) plan: Plan,
}
impl Plan {
    pub(super) fn require_effect(&self) -> Result<()> {
        self.validate_profile()?;
        require(
            self.version == 6
                || self.version == self.profile().version()
                || (self.version == 4
                    && self.network_topology.is_some()
                    && self.live_account_writers.is_none())
                || (self.version == 5
                    && self.network_topology.is_some()
                    && self.live_account_writers.is_some()),
            "DEPLOYMENT_LEGACY_PLAN_READ_ONLY",
        )
    }
    pub(super) fn source_matches(&self, current: &Value) -> Result<()> {
        self.source_matches_topology(current, self.network_topology.as_ref())
    }
    /// As `source_matches`, with `topology` in place of the frozen one, such as
    /// the frozen one with the default bridge an Engine restart recreated.
    pub(super) fn source_matches_topology(
        &self,
        current: &Value,
        topology: Option<&crate::networks::Topology>,
    ) -> Result<()> {
        require(
            model::projection(current) == model::projection(&self.source),
            "DEPLOYMENT_SOURCE_CHANGED",
        )?;
        if let Some(topology) = topology {
            topology.require_container(current)?;
        }
        Ok(())
    }
    pub(super) fn profile(&self) -> model::DeploymentProfile {
        self.preview.profile.unwrap_or_default()
    }
    fn validate_profile(&self) -> Result<()> {
        let profile = self.profile();
        let historical = self.version == 2 && profile == model::DeploymentProfile::ProtectedWebsite;
        let effective = if self.claim_adoption.is_some() {
            require(self.version == 6, "DEPLOYMENT_OPERATION_INVALID")?;
            if self.live_account_writers.is_some() {
                5
            } else if self.network_topology.is_some() {
                4
            } else {
                profile.version()
            }
        } else {
            self.version
        };
        require(
            (self.network_topology.is_some()
                && effective == 4
                && self.live_account_writers.is_none())
                || (self.network_topology.is_some()
                    && effective == 5
                    && self.live_account_writers.is_some())
                || (self.network_topology.is_none()
                    && (effective == profile.version() || historical)),
            "DEPLOYMENT_OPERATION_INVALID",
        )?;
        require(
            self.preview.profile == profile.preview(),
            "DEPLOYMENT_OPERATION_PROFILE_INVALID",
        )?;
        require(
            self.preview.preserved_networks
                == self
                    .network_topology
                    .as_ref()
                    .map(crate::networks::Topology::preview),
            "DEPLOYMENT_OPERATION_NETWORKS_INVALID",
        )?;
        require(
            self.preview.live_accounts
                == self
                    .live_account_writers
                    .as_ref()
                    .map(crate::live_accounts::Inventory::preview),
            "DEPLOYMENT_OPERATION_WRITERS_INVALID",
        )?;
        if let Some(writers) = &self.live_account_writers {
            require(
                effective == 5 && self.network_topology.is_some(),
                "DEPLOYMENT_OPERATION_WRITERS_INVALID",
            )?;
            writers.validate(&crate::service::data_source_value(&self.source)?.join("console"))?;
        }
        if let Some(topology) = &self.network_topology {
            topology.validate()?;
            model::supported_network_profile(&self.source, profile, topology)?;
            require(
                self.body["NetworkingConfig"] == topology.request()?,
                "DEPLOYMENT_OPERATION_NETWORKS_INVALID",
            )?;
            model::validate_profile_body(&self.source, &self.body, profile)?;
        } else if profile == model::DeploymentProfile::ProtectedWebsite {
            model::supported_profile(&self.source, profile)?;
            if historical {
                model::validate_legacy_invalid_body(&self.source, &self.body)?;
            } else {
                model::validate_profile_body(&self.source, &self.body, profile)?;
            }
        }
        let model_container =
            model::model_container::preview(&self.source, &self.body, &self.container)?;
        require(
            self.preview.model_container == model_container
                || (self.preview.model_container.is_none()
                    && model::model_container::recorded_before_preview(&self.source, &self.body)?),
            "DEPLOYMENT_OPERATION_MODEL_CONTAINER_INVALID",
        )?;
        require(
            self.preview.claim_adoption
                == self
                    .claim_adoption
                    .as_ref()
                    .map(|selected| selected.preview.clone()),
            "DEPLOYMENT_ADOPTION_SELECTION_INVALID",
        )?;
        if let Some(selected) = &self.claim_adoption {
            selected.validate(&self.source)?;
        }
        Ok(())
    }
    pub(super) fn candidate_matches(&self, actual: &Value, engine: &Engine) -> Result<()> {
        self.candidate_matches_topology(actual, self.network_topology.as_ref(), engine)
    }
    fn candidate_matches_topology(
        &self,
        actual: &Value,
        topology: Option<&crate::networks::Topology>,
        engine: &Engine,
    ) -> Result<()> {
        let matches = |body| {
            model::candidate_matches_selection(actual, &self.source, body, self.profile(), topology)
        };
        match matches(&self.body) {
            Err(error)
                if error.code() == model::CREATED_CONFIG_CHANGED
                    && actual["Config"]["Labels"] != self.body["Labels"] =>
            {
                // Docker applies image labels even for old plans that did not
                // materialize their defaults in the request. Verify the exact
                // immutable image and leave the recorded request unchanged.
                let id = model::image_id(model::string(&self.body, "Image")?)?;
                let image = engine.image(id)?;
                require(image["Id"] == id, "DEPLOYMENT_CREATED_IMAGE_CHANGED")?;
                let mut expected = self.body.clone();
                model::add_image_label_defaults(&mut expected, &image["Config"])?;
                matches(&expected)
            }
            result => result,
        }
    }
}
impl Operation {
    pub(super) fn candidate_matches(&self, current: &Value, engine: &Engine) -> Result<()> {
        let id = self.candidate()?;
        require(current["Id"] == id, "DEPLOYMENT_CANDIDATE_CHANGED")?;
        if self.trial_restart_disabled(&id)?
            || self.trial_created_without_restart()? && !self.trial_restart_promoted(&id)?
        {
            self.candidate_matches_without_restart(current, engine)
        } else {
            self.plan.candidate_matches(current, engine)
        }
    }

    pub(super) fn candidate_matches_without_restart(
        &self,
        current: &Value,
        engine: &Engine,
    ) -> Result<()> {
        require(
            current["HostConfig"]["RestartPolicy"] == Self::restart_disabled(),
            "DEPLOYMENT_CANDIDATE_RESTART_POLICY_UNCONFIRMED",
        )?;
        let mut original_policy = current.clone();
        original_policy["HostConfig"]["RestartPolicy"] =
            self.plan.body["HostConfig"]["RestartPolicy"].clone();
        self.plan.candidate_matches(&original_policy, engine)
    }

    pub(super) fn restart_disabled() -> Value {
        json!({"Name":"no","MaximumRetryCount":0})
    }
    pub(super) fn create(state: &Path, plan: Plan) -> Result<Self> {
        plan.require_effect()?;
        let parent = state.join("console-deployments");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&parent)?;
        private(&parent, true)?;
        let directory = parent.join(&plan.operation);
        std::fs::DirBuilder::new().mode(0o700).create(&directory)?;
        exclusive_json(&directory.join("plan.json"), &serde_json::to_value(&plan)?)?;
        Ok(Self { directory, plan })
    }
    pub(super) fn open(state: &Path, id: &str) -> Result<Self> {
        require(
            id.len() == 32
                && id
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "DEPLOYMENT_OPERATION_INVALID",
        )?;
        let directory = state.join("console-deployments").join(id);
        private(&directory, true)?;
        private(&directory.join("plan.json"), false)?;
        let plan: Plan = serde_json::from_slice(&read_bounded(
            &directory.join("plan.json"),
            16 * 1024 * 1024,
        )?)?;
        require(plan.operation == id, "DEPLOYMENT_OPERATION_INVALID")?;
        plan.validate_profile()?;
        Ok(Self { directory, plan })
    }
    pub(super) fn record(&self, name: &str, data: &Value) -> Result<()> {
        self.record_written(name, data).map(|_| ())
    }
    pub(super) fn record_written(&self, name: &str, data: &Value) -> Result<Vec<u8>> {
        let raw = serde_json::to_vec(&json!({
            "schema":"reverie-console-deployment-receipt-v1","operation":self.plan.operation,"phase":name,"data":data}))?;
        crate::installation::exclusive_bytes(&self.directory.join(format!("{name}.json")), &raw)?;
        Ok(raw)
    }
    pub(super) fn read_record(&self, name: &str) -> Result<Value> {
        let path = self.directory.join(format!("{name}.json"));
        if std::fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(DeploymentError::missing_record(name));
        }
        private(&path, false)?;
        let value: Value = serde_json::from_slice(&read_bounded(&path, 64 * 1024)?)?;
        require(
            value["schema"] == "reverie-console-deployment-receipt-v1"
                && value["operation"] == self.plan.operation
                && value["phase"] == name
                && value["data"].is_object(),
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        Ok(value["data"].clone())
    }
    pub(super) fn exists(&self, name: &str) -> bool {
        self.directory.join(format!("{name}.json")).exists()
    }
    pub(super) fn record_present(&self, name: &str) -> Result<bool> {
        let path = self.directory.join(format!("{name}.json"));
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
            Ok(_) => {
                private(&path, false)?;
                Ok(true)
            }
        }
    }
    pub(super) fn candidate(&self) -> Result<String> {
        let value = self.read_record("candidate")?;
        Ok(model::cid(model::string(&value, "id")?)?.to_owned())
    }
    pub(super) fn readiness_target(&self, candidate: bool) -> Result<(String, bool)> {
        if candidate {
            Ok((self.candidate()?, true))
        } else {
            Ok((
                model::string(&self.plan.source, "Id")?.to_owned(),
                model::uses_front(&self.plan.source["Config"])?,
            ))
        }
    }
    pub(super) fn prepared(&self) -> Result<()> {
        let value = self.read_record("prepared")?;
        require(
            value["validated"] == true && value["candidateId"] == self.candidate()?,
            "DEPLOYMENT_CANDIDATE_UNVALIDATED",
        )
    }
    pub(super) fn boot_rehearsed(&self) -> Result<bool> {
        if !self.record_present("boot-rehearsal")? {
            return Ok(false);
        }
        require(
            self.read_record("boot-rehearsal")? == self.boot_rehearsal_receipt(),
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        Ok(true)
    }
    pub(super) fn record_boot_rehearsal(&self) -> Result<()> {
        self.record("boot-rehearsal", &self.boot_rehearsal_receipt())
    }
    pub(super) fn compatible_trial_receipt(&self) -> Value {
        json!({"protocol":"reverie-website-compatible-rollback-v1",
            "original":self.plan.source["Image"],"candidate":self.plan.body["Image"]})
    }
    pub(super) fn compatible_trial(&self) -> Result<bool> {
        self.boot_effect_recorded("compatible-trial", &self.compatible_trial_receipt())
    }
    pub(super) fn candidate_start_confirmed(&self) -> Result<bool> {
        self.boot_effect_recorded("started", &json!({"id":self.candidate()?}))
    }
    pub(super) fn trial_created_without_restart(&self) -> Result<bool> {
        self.boot_effect_recorded(
            "trial-create-without-restart",
            &self.compatible_trial_receipt(),
        )
    }
    pub(super) fn trial_restart_promoted(&self, id: &str) -> Result<bool> {
        Ok(self.trial_restart_promotion_settled(id)? == Some(true))
    }
    fn trial_restart_promotion_settled(&self, id: &str) -> Result<Option<bool>> {
        if !self.record_present("trial-restart-promotion-settled")? {
            return Ok(None);
        }
        let settled = self.read_record("trial-restart-promotion-settled")?;
        let outcome = model::string(&settled, "outcome")?;
        let attempt = self.read_record("trial-restart-promote-attempt")?;
        let epoch = model::string(&attempt, "startedAt")?;
        require(
            !epoch.is_empty()
                && attempt == json!({"id":id,"startedAt":epoch})
                && matches!(outcome, "updated" | "stopped" | "unsent")
                && settled == json!({"id":id,"startedAt":epoch,"outcome":outcome})
                && self.boot_effect_recorded("trial-readiness-observed", &attempt)?
                && self.trial_created_without_restart()?
                && self.compatible_trial()?,
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        Ok(Some(outcome == "updated"))
    }
    pub(super) fn trial_restart_disabled(&self, id: &str) -> Result<bool> {
        let selected = json!({"id":id});
        if !self.boot_effect_recorded("trial-restart-disabled", &selected)? {
            return Ok(false);
        }
        require(
            self.boot_effect_recorded("trial-restart-disable-attempt", &selected)?
                && self.compatible_trial()?
                && self.plan.body["HostConfig"]["RestartPolicy"]["Name"] == "unless-stopped",
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        Ok(true)
    }
    pub(super) fn compatible_trial_stopped(&self, id: &str) -> Result<Option<String>> {
        if !self.record_present("compatible-trial-stopped")? {
            return Ok(None);
        }
        let attempt = self.read_record("compatible-trial-stop-attempt")?;
        let epoch = model::string(&attempt, "startedAt")?;
        require(
            attempt == json!({"id":id,"startedAt":epoch})
                && !epoch.is_empty()
                && self.read_record("compatible-trial-stopped")? == attempt,
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        Ok(Some(epoch.to_owned()))
    }
    pub(super) fn verified_snapshot(&self) -> bool {
        self.receipt_valid("snapshot")
    }
    fn boot_rehearsal_receipt(&self) -> Value {
        json!({"version":1,"image":self.plan.body["Image"],"httpReady":true,"removed":true})
    }
    pub(super) fn boot_effect_recorded(&self, phase: &str, expected: &Value) -> Result<bool> {
        if !self.record_present(phase)? {
            return Ok(false);
        }
        require(
            self.read_record(phase)? == *expected,
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        Ok(true)
    }
    pub(super) fn boot_check_id(&self) -> Result<Option<String>> {
        if !self.record_present("boot-created")? {
            return Ok(None);
        }
        let created = self.read_record("boot-created")?;
        Ok(Some(model::cid(model::string(&created, "id")?)?.to_owned()))
    }
    pub(super) fn boot_check_closed(&self) -> Result<bool> {
        if !self.record_present("boot-closed")? {
            return Ok(false);
        }
        let id = self
            .boot_check_id()?
            .ok_or_else(|| DeploymentError::new("DEPLOYMENT_RECEIPT_UNCONFIRMED"))?;
        self.boot_effect_recorded("boot-closed", &json!({"id":id}))
    }
    pub(super) fn boot_check_unsettled(&self) -> Result<bool> {
        Ok(self.record_present("boot-create-attempt")? && !self.boot_check_closed()?)
    }
    pub(super) fn require_boot_closed(&self) -> Result<()> {
        if self.boot_check_unsettled()? {
            return Err(
                DeploymentError::new("DEPLOYMENT_BOOT_CHECK_EFFECT_UNSETTLED")
                    .with_detail(json!({"operation":self.plan.operation})),
            );
        }
        Ok(())
    }
    /// A fresh process cannot infer that an unacknowledged Engine request has
    /// settled from container state. A request may still take effect later.
    pub(super) fn unsettled_forward_effect(&self) -> Result<Option<&'static str>> {
        if !self.record_present("bounded-cutover")? {
            return Ok(None);
        }
        require(
            self.read_record("bounded-cutover")?["version"] == 1,
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        for (attempt, acknowledgment, candidate) in [
            ("stop-attempt", "stop-acknowledged", false),
            ("old-rename-attempt", "old-renamed", false),
            ("new-rename-attempt", "new-renamed", true),
            ("start-attempt", "started", true),
            (
                "trial-restart-disable-attempt",
                "trial-restart-disabled",
                true,
            ),
            (
                "compatible-trial-stop-attempt",
                "compatible-trial-stopped",
                true,
            ),
            (
                "trial-restart-promote-attempt",
                "trial-restart-promotion-settled",
                true,
            ),
        ] {
            if !self.record_present(attempt)? {
                continue;
            }
            self.read_record(attempt)?;
            if !self.record_present(acknowledgment)? {
                return Ok(Some(attempt));
            }
            let expected = if candidate {
                self.candidate()?
            } else {
                model::string(&self.plan.source, "Id")?.to_owned()
            };
            require(
                self.read_record(acknowledgment)?["id"] == expected,
                "DEPLOYMENT_RECEIPT_UNCONFIRMED",
            )?;
            if acknowledgment == "compatible-trial-stopped" {
                self.compatible_trial_stopped(&expected)?;
            }
            if acknowledgment == "trial-restart-disabled" {
                self.trial_restart_disabled(&expected)?;
            }
            if acknowledgment == "trial-restart-promotion-settled" {
                self.trial_restart_promotion_settled(&expected)?;
            }
        }
        Ok(None)
    }
    pub(super) fn require_settled_forward(&self) -> Result<()> {
        if let Some(effect) = self.unsettled_forward_effect()? {
            return Err(DeploymentError::new("DEPLOYMENT_FORWARD_EFFECT_UNSETTLED")
                .with_detail(json!({"effect":effect})));
        }
        Ok(())
    }
    pub(super) fn require_forward_open(&self) -> Result<()> {
        for phase in ["prestop-rollback", "rollback-attempt", "restored"] {
            require(
                !self.record_present(phase)?,
                "DEPLOYMENT_SWAP_ALREADY_ATTEMPTED",
            )?;
        }
        Ok(())
    }
    pub(super) fn may_prune_snapshot(&self) -> Result<bool> {
        if !self.record_present("bounded-delta-work")? {
            return Ok(true);
        }
        self.read_record("bounded-delta-work")?;
        if !self.record_present("bounded-delta-settled")? {
            return Ok(false);
        }
        require(
            self.read_record("bounded-delta-settled")?["closed"] == true,
            "DEPLOYMENT_RECEIPT_UNCONFIRMED",
        )?;
        Ok(true)
    }
    pub(super) fn status(&self) -> Result<DeploymentStatus> {
        let mut stage = "PREVIEW";
        for (file, value) in [
            ("claim-attempt", "CLAIM_HANDOVER_UNCONFIRMED"),
            ("claim-acquired", "CLAIMED"),
            ("create-attempt", "CREATE_UNCONFIRMED"),
            ("invalid-create-refused", "INVALID_CREATE_REFUSED"),
            ("candidate", "CANDIDATE_UNVALIDATED"),
            ("prepared", "PREPARED"),
            ("stop-attempt", "STOP_UNCONFIRMED"),
            ("snapshot", "SNAPSHOT_VERIFIED"),
            ("old-rename-attempt", "SWAP_UNCONFIRMED"),
            ("start-attempt", "START_UNCONFIRMED"),
            ("ready", "HYBRID_READY"),
            ("rollback-attempt", "ROLLBACK_UNCONFIRMED"),
            ("prestop-rollback", "PRESTOP_ROLLBACK_UNCONFIRMED"),
            ("restored", "RESTORED"),
            ("successor-attempt", "CLAIM_HANDOVER_UNCONFIRMED"),
            ("superseded", "SUPERSEDED"),
        ] {
            if !self.record_present(file)? {
                continue;
            }
            let valid = self.receipt_valid(file);
            stage = if valid { value } else { "RECEIPT_UNCONFIRMED" };
        }
        if matches!(
            stage,
            "STOP_UNCONFIRMED"
                | "SNAPSHOT_VERIFIED"
                | "SWAP_UNCONFIRMED"
                | "START_UNCONFIRMED"
                | "HYBRID_READY"
        ) && self.unsettled_forward_effect()?.is_some()
        {
            stage = "FORWARD_EFFECT_UNSETTLED";
        }
        if self.boot_check_unsettled()? {
            stage = "BOOT_REHEARSAL_UNSETTLED";
        }
        let employee_readiness = self.employee_readiness(stage)?;
        Ok(DeploymentStatus {
            operation: self.plan.operation.clone(),
            stage: stage.into(),
            candidate_id: if self.exists("candidate") {
                Some(self.candidate()?)
            } else {
                None
            },
            source_id: model::string(&self.plan.source, "Id")?.to_owned(),
            backup_verified: if self.exists("unverified-backup-accepted") {
                Some(false)
            } else if self.exists("snapshot") && self.receipt_valid("snapshot") {
                Some(true)
            } else {
                None
            },
            employee_readiness,
            diagnostic: self.snapshot_diagnostic()?,
            automatic_restore: self.automatic_restore()?,
            external_start: self.external_start()?,
            readiness_failure: None,
            backup_retention: None,
        })
    }

    fn employee_readiness(&self, stage: &str) -> Result<Option<crate::EmployeeReadiness>> {
        if stage != "HYBRID_READY" {
            return Ok(None);
        }
        let mut ready = self.read_record("ready")?;
        let readiness = serde_json::from_value(ready["employeeReadiness"].take()).ok();
        if readiness == Some(crate::EmployeeReadiness::OneSeatVerified)
            && (!ready["employeeTrial"].is_object()
                || ready["employeeTrial"]["candidate"] != self.candidate()?
                || !self.boot_effect_recorded(
                    model::EMPLOYEE_TRIAL_OBSERVED,
                    &ready["employeeTrial"],
                )?)
        {
            return Ok(None);
        }
        Ok(readiness)
    }
    fn receipt_valid(&self, file: &str) -> bool {
        match file {
            "invalid-create-refused" => self
                .assert_invalid_create_refused(&self.plan.source)
                .is_ok(),
            "claim-acquired" => self
                .read_record(file)
                .is_ok_and(|r| r["operation"] == self.plan.operation),
            "superseded" => self.read_record(file).is_ok_and(|r| {
                self.read_record("successor-attempt").is_ok_and(|attempt| {
                    r["successor"].is_string()
                        && r["successor"] == attempt["successor"]
                        && r["claimDigest"].is_string()
                        && r["claimDigest"] == attempt["claimDigest"]
                })
            }),
            "prepared" => self.prepared().is_ok(),
            "snapshot" => self
                .read_record(file)
                .is_ok_and(|r| r["sha256"].as_str().is_some_and(|s| s.len() == 64)),
            "ready" => self.read_record(file).is_ok_and(|r| {
                r["mode"] == "hybrid-rust-front"
                    && r["containerId"] == self.candidate().unwrap_or_default()
                    && r["brokerChanged"] == false
            }),
            "restored" => self.read_record(file).is_ok_and(|r| {
                r["containerId"] == self.plan.source["Id"]
                    && r["dataRestored"] == false
                    && r["brokerChanged"] == false
            }),
            _ => true,
        }
    }
    pub(super) fn attempt(&self, phase: &str) -> Result<()> {
        self.record(phase, &json!({"state":"ATTEMPT_NO_AUTOMATIC_RETRY"}))
    }
}
