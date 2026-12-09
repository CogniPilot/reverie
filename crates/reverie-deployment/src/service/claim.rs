//! One-shot successor of a verified terminal claim under the original update lock.
use super::*;
mod file;
use file::ClaimFile;
#[cfg(test)]
mod tests;

pub(super) struct PreparedClaim<'a> {
    service: &'a DeploymentService,
    active: ClaimFile,
    successor: Option<Box<Successor>>,
}
struct Successor {
    previous: Operation,
    terminal: &'static str,
    pending: ClaimFile,
    archived: ClaimFile,
    replacement: ClaimFile,
    next: String,
}
impl PreparedClaim<'_> {
    pub(super) fn finish(self, operation: &Operation, current: &Value) -> Result<()> {
        let installation = &self.service.installation;
        installation.current()?;
        assert_source(installation, operation, current)?;
        self.active.assert_current()?;
        let Some(successor) = self.successor else {
            return require(
                self.active.selected()? == operation.plan.operation,
                "DEPLOYMENT_OTHER_OPERATION_ACTIVE",
            );
        };
        require(
            successor.next == operation.plan.operation,
            "DEPLOYMENT_OTHER_OPERATION_ACTIVE",
        )?;
        successor.pending.assert_current()?;
        successor.archived.assert_current()?;
        if let Some(selection) = &operation.plan.claim_adoption {
            self.service
                .require_adoption_current(selection, current, true)?;
        } else {
            successor.previous.assert_claim_source(
                successor.terminal,
                current,
                operation.plan.network_topology.as_ref(),
                &self.service.engine,
            )?;
        }
        successor.replacement.assert_current()?;
        installation.current()?;
        successor.pending.assert_current()?;
        self.active.assert_current()?;
        // All temporary-file writes, syncs and real source observation precede
        // this adjacent original-claim identity check and atomic replacement.
        std::fs::rename(&successor.replacement.path, &self.active.path)?;
        let destination_synced = installation::sync_directory(&installation.state);
        let source_synced = installation::sync_directory(&operation.directory);
        DeploymentError::finalized(destination_synced, source_synced)?;
        successor.replacement.assert_renamed(&self.active.path)?;
        operation.record(
            "claim-acquired",
            &json!({"operation":operation.plan.operation,
            "predecessor":successor.previous.plan.operation}),
        )?;
        successor.previous.record(
            "superseded",
            &json!({"successor":operation.plan.operation,
            "claimDigest":installation::digest(&self.active.bytes)}),
        )
    }
}
impl DeploymentService {
    pub(super) fn claim(
        &self,
        operation: &Operation,
        current: &Value,
    ) -> Result<PreparedClaim<'_>> {
        self.installation.current()?;
        assert_source(&self.installation, operation, current)?;
        let path = self
            .installation
            .state
            .join("console-deployment-active.json");
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                require(
                    operation.plan.claim_adoption.is_none(),
                    "DEPLOYMENT_ADOPTION_PREDECESSOR_CHANGED",
                )?;
                let bytes = serde_json::to_vec(&json!({"operation":operation.plan.operation}))?;
                installation::exclusive_bytes(&path, &bytes)?;
                Ok(PreparedClaim {
                    service: self,
                    active: ClaimFile::capture_written(path, &bytes)?,
                    successor: None,
                })
            }
            Err(error) => Err(error.into()),
            Ok(_) => self.prepare_successor(operation, current, ClaimFile::capture(path)?),
        }
    }
    fn prepare_successor(
        &self,
        operation: &Operation,
        current: &Value,
        active: ClaimFile,
    ) -> Result<PreparedClaim<'_>> {
        require(
            !operation.record_present("claim-attempt")?,
            "DEPLOYMENT_CLAIM_HANDOVER_ALREADY_ATTEMPTED",
        )?;
        let previous = self.operation(&active.selected()?)?;
        previous.require_boot_closed()?;
        let terminal = if let Some(selection) = &operation.plan.claim_adoption {
            require(
                active.selected()? == selection.preview.previous_operation,
                "DEPLOYMENT_ADOPTION_PREDECESSOR_CHANGED",
            )?;
            self.require_adoption_current(selection, current, false)?;
            operation.record("adoption-selected", &serde_json::to_value(selection)?)?;
            "STALE_READY_ADOPTION"
        } else {
            previous.claim_terminal(
                current,
                operation.plan.network_topology.as_ref(),
                &self.engine,
            )?
        };
        let attempt = json!({"successor":operation.plan.operation,"claimDigest":installation::digest(&active.bytes)});
        // The active predecessor is latched BEFORE any archive/replacement work.
        // An uncertain outcome never becomes a replayable completed claim.
        let pending_bytes = previous.record_written("successor-attempt", &attempt)?;
        operation.record(
            "claim-attempt",
            &json!({"predecessor":previous.plan.operation,
            "terminal":terminal,"claimDigest":installation::digest(&active.bytes)}),
        )?;
        let pending = ClaimFile::capture_written(
            previous.directory.join("successor-attempt.json"),
            &pending_bytes,
        )?;
        let archive = operation.directory.join("claim-before.json");
        installation::exclusive_bytes(&archive, &active.bytes)?;
        let archived = ClaimFile::capture_written(archive, &active.bytes)?;
        let replacement = operation.directory.join("claim-next.json");
        let replacement_bytes = serde_json::to_vec(&json!({"operation":operation.plan.operation}))?;
        installation::exclusive_bytes(&replacement, &replacement_bytes)?;
        let replacement = ClaimFile::capture_written(replacement, &replacement_bytes)?;
        Ok(PreparedClaim {
            service: self,
            active,
            successor: Some(Box::new(Successor {
                previous,
                terminal,
                pending,
                archived,
                replacement,
                next: operation.plan.operation.clone(),
            })),
        })
    }
}
pub(super) fn active_status(service: &DeploymentService) -> Result<DeploymentStatus> {
    let path = service
        .installation
        .state
        .join("console-deployment-active.json");
    if std::fs::symlink_metadata(&path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(DeploymentError::new("DEPLOYMENT_NO_ACTIVE_OPERATION"));
    }
    let active = ClaimFile::capture(path)?;
    let status = service.status(&active.selected()?)?;
    active.assert_current()?;
    Ok(status)
}
pub(super) fn selected(installation: &Installation) -> Result<String> {
    ClaimFile::capture(installation.state.join("console-deployment-active.json"))?.selected()
}
fn assert_source(
    installation: &Installation,
    operation: &Operation,
    current: &Value,
) -> Result<()> {
    let selected = &operation.plan.source;
    operation.plan.source_matches(current)?;
    require(
        operation.plan.container == installation.name
            && operation.plan.installation_revision == installation.revision
            && current["Name"] == format!("/{}", installation.name)
            && current["State"]["Running"] == true
            && current["State"]["Paused"] == false
            && current["State"]["Restarting"] == false
            && current["State"]["Dead"] == false
            && current["State"]["Pid"].as_u64().is_some_and(|pid| pid > 0)
            && current["State"]["Pid"] == selected["State"]["Pid"]
            && current["State"]["StartedAt"] == selected["State"]["StartedAt"],
        "DEPLOYMENT_SOURCE_CHANGED",
    )
}
