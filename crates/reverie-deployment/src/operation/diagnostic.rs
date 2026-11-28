use super::*;

impl Operation {
    pub(crate) fn snapshot_diagnostic(&self) -> Result<Option<Value>> {
        if !self.record_present("snapshot-refused")? {
            return Ok(None);
        }
        let raw = read_bounded(&self.directory.join("snapshot-refused.json"), 64 * 1024)?;
        crate::error::decode_receipt(&raw, &self.plan.operation).map(Some)
    }
    pub(crate) fn record_snapshot_refusal(&self, error: DeploymentError) -> DeploymentError {
        let diagnostic = error.diagnostic();
        match self.record("snapshot-refused", &diagnostic) {
            Ok(()) => error,
            Err(write) => error.with_finalizer(write),
        }
    }
    /// The journaled decision to bring the original console back after a
    /// failed apply, with the outcome the later receipts establish.
    pub(crate) fn automatic_restore(&self) -> Result<Option<Value>> {
        if !self.record_present("automatic-restore")? {
            return Ok(None);
        }
        let mut data = self.read_record("automatic-restore")?;
        let outcome = if data["decision"] != "ADMITTED" || self.external_start()?.is_some() {
            // An office started again by someone else was not restored by this decision.
            "NOT_ATTEMPTED"
        } else if self.record_present("restored")? {
            "RESTORED"
        } else if self.record_present("rollback-attempt")? {
            "UNPROVEN"
        } else {
            "NOT_ATTEMPTED"
        };
        data["outcome"] = json!(outcome);
        Ok(Some(data))
    }
    /// The original office that `rollback` found already running again and
    /// recorded as restored without any Docker effect: its process and start.
    pub(crate) fn external_start(&self) -> Result<Option<Value>> {
        if !self.record_present("restored")? {
            return Ok(None);
        }
        let restored = self.read_record("restored")?;
        Ok((restored["observedExternalStart"] == true).then(|| {
            json!({"observedPid":restored["observedPid"],
                "observedStartedAt":restored["observedStartedAt"]})
        }))
    }
}
impl Operation {
    /// The one-attempt latch is the observation-only one of an office found
    /// running again (`observedExternalStart`).
    pub(crate) fn latched_external_start(&self) -> Result<bool> {
        if !self.record_present("rollback-attempt")? {
            return Ok(false);
        }
        let latch = self.read_record("rollback-attempt")?;
        Ok(latch["state"] == "OBSERVATION_ONLY_NO_NATIVE_EFFECTS"
            && latch["observedExternalStart"] == true)
    }
}
