use super::*;

const NOT_TERMINAL: &str = "DEPLOYMENT_PREDECESSOR_NOT_TERMINAL";

impl Operation {
    pub(crate) fn stale_ready(&self, own_pending: bool) -> Result<()> {
        self.prepared()?;
        for name in [
            "rollback-attempt",
            "restored",
            "superseded",
            "invalid-create-refused",
        ] {
            require(
                !self.record_present(name)?,
                "DEPLOYMENT_PREDECESSOR_NOT_TERMINAL",
            )?;
        }
        require(
            own_pending || !self.record_present("successor-attempt")?,
            "DEPLOYMENT_CLAIM_HANDOVER_ALREADY_ATTEMPTED",
        )?;
        let ready = self.read_record("ready")?;
        require(
            ready["mode"] == "hybrid-rust-front"
                && ready["brokerChanged"] == false
                && ready["containerId"] == self.candidate()?,
            "DEPLOYMENT_PREDECESSOR_NOT_TERMINAL",
        )
    }
    pub(crate) fn claim_terminal(
        &self,
        current: &Value,
        current_topology: Option<&crate::networks::Topology>,
        engine: &Engine,
    ) -> Result<&'static str> {
        require(
            !self.record_present("successor-attempt")? && !self.record_present("superseded")?,
            "DEPLOYMENT_CLAIM_HANDOVER_ALREADY_ATTEMPTED",
        )?;
        let terminal = if self.record_present("invalid-create-refused")? {
            "INVALID_CREATE_REFUSED"
        } else if self.record_present("rollback-attempt")? || self.record_present("restored")? {
            "RESTORED"
        } else if self.record_present("ready")? {
            "HYBRID_READY"
        } else {
            return Err(self.not_terminal());
        };
        self.assert_claim_source(terminal, current, current_topology, engine)?;
        Ok(terminal)
    }
    pub(crate) fn assert_claim_source(
        &self,
        terminal: &str,
        current: &Value,
        current_topology: Option<&crate::networks::Topology>,
        engine: &Engine,
    ) -> Result<()> {
        if terminal == "INVALID_CREATE_REFUSED" {
            return self.assert_invalid_create_refused(current);
        }
        if terminal == "HYBRID_READY" {
            require(
                !self.record_present("rollback-attempt")? && !self.record_present("restored")?,
                "DEPLOYMENT_PREDECESSOR_NOT_TERMINAL",
            )?;
            let receipt = self.read_record("ready")?;
            let candidate = self.candidate()?;
            require(
                receipt["mode"] == "hybrid-rust-front"
                    && receipt["brokerChanged"] == false
                    && receipt["containerId"] == candidate
                    && current["Id"] == candidate,
                "DEPLOYMENT_PREDECESSOR_SOURCE_CHANGED",
            )?;
            if let (Some(previous), Some(current_topology)) =
                (&self.plan.network_topology, current_topology)
            {
                previous.require_claim_successor(current_topology, current, engine)?;
                return self.plan.candidate_matches_topology(
                    current,
                    Some(current_topology),
                    engine,
                );
            }
            self.plan.candidate_matches(current, engine)
        } else {
            require(terminal == "RESTORED", NOT_TERMINAL)?;
            self.assert_restored_source(current, engine)
        }
    }
    /// The original office that this operation returned to, or that `rollback`
    /// found running again (`observedExternalStart`), is the current source.
    /// The Engine may have recreated its default bridge since the preview.
    fn assert_restored_source(&self, current: &Value, engine: &Engine) -> Result<()> {
        if !self.record_present("rollback-attempt")? || !self.record_present("restored")? {
            return Err(self.not_terminal());
        }
        let receipt = self.read_record("restored")?;
        let recreated = match &self.plan.network_topology {
            Some(topology) => topology.after_engine_restart(engine)?,
            None => None,
        };
        self.plan.source_matches_topology(
            current,
            recreated.as_ref().or(self.plan.network_topology.as_ref()),
        )?;
        require(
            receipt["containerId"] == self.plan.source["Id"]
                && receipt["dataRestored"] == false
                && receipt["brokerChanged"] == false
                && (receipt["observedExternalStart"].is_null()
                    || (receipt["observedExternalStart"] == true
                        && receipt["observedPid"].as_u64().is_some_and(|pid| pid > 0)
                        && receipt["observedStartedAt"].is_string())),
            "DEPLOYMENT_PREDECESSOR_SOURCE_CHANGED",
        )
    }
    /// This operation holds the claim and has not ended: the next update can
    /// take the claim over only once it is closed. `detail` names it and its
    /// stage; the client names the `rollback` command that closes it.
    fn not_terminal(&self) -> DeploymentError {
        DeploymentError::new(NOT_TERMINAL).with_detail(json!({
            "operation":self.plan.operation,
            "stage":self.status().ok().map(|status| status.stage),
            "closedBy":"rollback",
        }))
    }
}
