//! Bring the original console back when an apply that stopped it fails.
//!
//! The effects are exactly those of `rollback`: its one journaled attempt, a
//! fresh observation of both containers, the bind and network checks, and a
//! readiness check before the restored receipt. Nothing here restores data,
//! deletes a container or retries a request.
//!
//! The restore is issued only while the candidate has provably never run:
//! the Engine still reports it in its initial `created` state. Once the new
//! console may have written data, returning to the old code is the owner's
//! decision, because the old console may not read what the new one wrote.
//! A lost Engine response also stops here: the container may still be
//! changing, and a second request could race the first.
use super::*;
use crate::error::SourceRestore;

const CANDIDATE_STARTED: &str = "DEPLOYMENT_AUTOMATIC_RESTORE_CANDIDATE_STARTED";
const OUTCOME_UNKNOWN: &str = "DEPLOYMENT_AUTOMATIC_RESTORE_OUTCOME_UNKNOWN";
const ENGINE_RESTARTED: &str = "DEPLOYMENT_ENGINE_RESTARTED";

impl DeploymentService {
    /// Wrap one apply. `stopped_before` is whether the stop was already
    /// journaled when this call began; only the call that journals the stop
    /// restores the console it stopped.
    pub(super) fn restoring_source<T>(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        stopped_before: bool,
        result: Result<T>,
    ) -> Result<T> {
        match result {
            Err(failure) if !stopped_before && operation.exists("stop-attempt") => {
                Err(self.restore_after_failure(operation, pins, failure))
            }
            other => other,
        }
    }
    fn restore_after_failure(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        failure: DeploymentError,
    ) -> DeploymentError {
        let failure = self.engine_restarted(operation, pins, failure);
        let admitted = self.restore_admitted(operation, &failure);
        // The decision and its cause are durable before any restore effect.
        let journaled = operation.record(
            "automatic-restore",
            &json!({
                "cause":failure.diagnostic(),
                "decision":if admitted.is_ok() { "ADMITTED" } else { "REFUSED" },
                "refusal":admitted.as_ref().err().map(DeploymentError::diagnostic),
            }),
        );
        let restore = match (admitted, journaled) {
            (Ok(()), Ok(())) => match self.recovery_rollback(operation) {
                Ok(_) => SourceRestore::Restored,
                Err(error) if operation.exists("rollback-attempt") => {
                    SourceRestore::Unproven(error)
                }
                Err(error) => SourceRestore::NotAttempted(error),
            },
            (Err(refusal), Ok(())) => SourceRestore::NotAttempted(refusal),
            (Ok(()), Err(write)) => SourceRestore::NotAttempted(write),
            (Err(refusal), Err(write)) => {
                SourceRestore::NotAttempted(refusal.with_finalizer(write))
            }
        };
        failure.with_source_restore(restore)
    }
    /// A failure that came with a restart of the Engine is reported as
    /// `DEPLOYMENT_ENGINE_RESTARTED`, with its own failure kept beneath it. The
    /// restart shows as the Engine socket created again or the default bridge
    /// recreated, once the Engine answers again (waited for, within a bound).
    /// See `restore_admitted` for when a response lost to the restart may
    /// still be restored after.
    fn engine_restarted(
        &self,
        operation: &Operation,
        pins: &crate::pins::Pins,
        failure: DeploymentError,
    ) -> DeploymentError {
        let socket = pins.engine_socket_replaced();
        if !socket && failure.outcome_unknown() {
            // Nothing shows a restart: a lost response still stops here.
            return failure;
        }
        let answered = self
            .await_engine(super::recovery::ENGINE_RESTART_BOUND)
            .is_ok();
        let bridge = answered
            && operation
                .plan
                .network_topology
                .as_ref()
                .is_some_and(|topology| topology.bridge_recreated(&self.engine));
        if !socket && !bridge {
            return failure;
        }
        DeploymentError::new(ENGINE_RESTARTED)
            .with_detail(json!({"engineSocketReplaced":socket,
                "defaultBridgeRecreated":bridge,"engineAnswered":answered}))
            .with_finalizer(failure)
    }
    /// A response lost to an Engine restart holds the restore back unless
    /// nothing can still come of it: the stop was the last effect this update
    /// journaled (once a rename or the candidate start was sent, the candidate
    /// may have run even though a restarted daemon still shows it `created`),
    /// and every lost request went through a socket file the Engine has since
    /// replaced (a request queued on the new socket may still be carried out).
    fn lost_response_settled(
        &self,
        operation: &Operation,
        failure: &DeploymentError,
    ) -> Result<bool> {
        if failure.code() != ENGINE_RESTARTED {
            return Ok(false);
        }
        for later in ["old-rename-attempt", "new-rename-attempt", "start-attempt"] {
            if operation.record_present(later)? {
                return Ok(false);
            }
        }
        Ok(operation.record_present("stop-attempt")? && self.engine.lost_only_to_replaced_socket())
    }
    fn restore_admitted(&self, operation: &Operation, failure: &DeploymentError) -> Result<()> {
        require(
            !failure.outcome_unknown() || self.lost_response_settled(operation, failure)?,
            OUTCOME_UNKNOWN,
        )?;
        require(
            !operation.record_present("rollback-attempt")?,
            "DEPLOYMENT_ROLLBACK_ALREADY_ATTEMPTED",
        )?;
        require(!operation.record_present("started")?, CANDIDATE_STARTED)?;
        let candidate = self.engine.container(&operation.candidate()?)?;
        require(
            candidate["State"]["Running"] == false && candidate["State"]["Status"] == "created",
            CANDIDATE_STARTED,
        )
    }
}
#[cfg(test)]
mod tests;
