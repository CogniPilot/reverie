//! A return to the original office after the Docker Engine restarted.
//!
//! An Engine restart (a host upgrade that restarts `docker.service`, for
//! one) stops every container and changes exactly two facts this tool froze
//! at preview, neither of them a grant: it creates the Engine socket again
//! at its fixed path, and it recreates the built-in default bridge under a
//! new ID. A return to the original office accepts both, under the checks
//! in `pins::socket` and `networks::restart`; every other bind, network,
//! container and configuration check is the exact one of the update.
//!
//! This applies only to returning to the original office: `rollback`, the
//! automatic restore after a failed apply, and the readiness observation of
//! a restored operation. Preview, prepare and apply keep their exact pins, so
//! an update never proceeds across an Engine restart.
use super::*;

/// Longest wait for a restarting Engine to answer again.
pub(super) const ENGINE_RESTART_BOUND: Duration = Duration::from_secs(300);

impl DeploymentService {
    /// The operation as a return to the original office checks it, in memory
    /// only: without the worker bridges the office has left since the
    /// preview, and with the Engine's recreated default bridge in place of the
    /// frozen one.
    pub(super) fn recovery_operation(&self, operation: &Operation) -> Result<Operation> {
        let mut recovered = Operation::open(&self.installation.state, &operation.plan.operation)?;
        if let Some(frozen) = &recovered.plan.network_topology {
            let source = self
                .engine
                .container(model::string(&recovered.plan.source, "Id")?)?;
            let kept = frozen.without_departed_workers(&source)?;
            let recreated = kept.after_engine_restart(&self.engine)?;
            recovered.plan.network_topology = Some(recreated.unwrap_or(kept));
        }
        Ok(recovered)
    }
    /// Fresh bind pins of the original office, with an Engine socket created
    /// again accepted in place of the saved one.
    pub(super) fn recovery_pins(&self, operation: &Operation) -> Result<crate::pins::Pins> {
        let pins = crate::pins::Pins::capture_for_return(&operation.plan.source)?;
        match pins.matches_reanchored(&operation.plan.bind_identities) {
            Ok(_) => Ok(pins),
            Err(error) => DeploymentError::finalized(Err(error), pins.close()),
        }
    }
    /// The original office as it runs after a return to it: the planned
    /// container and configuration, every frozen network unchanged (the
    /// default bridge as the recovery view has it), and any worker bridge it
    /// has joined since the preview verified as a ready handover verifies it
    /// (`networks::worker`), since a running office joins employees' bridges.
    pub(super) fn restored_source_selection(
        &self,
        operation: &Operation,
        current: &Value,
    ) -> Result<()> {
        operation.plan.source_matches_topology(current, None)?;
        let Some(frozen) = &operation.plan.network_topology else {
            return Ok(());
        };
        let joined = frozen.require_frozen_endpoints(current)?;
        frozen.require_current(&self.engine)?;
        if joined {
            let observed = crate::networks::Topology::capture(current, &self.engine)?;
            frozen.require_return_successor(&observed, current, &self.engine)?;
        }
        Ok(())
    }
    /// `rollback` over the recovery view of the operation.
    pub(super) fn recovery_rollback(&self, operation: &Operation) -> Result<DeploymentStatus> {
        let operation = self.recovery_operation(operation)?;
        let pins = self.recovery_pins(&operation)?;
        let result = self.rollback_pinned(&operation, &pins);
        DeploymentError::finalized(result, pins.close())
    }
    /// Wait, within `bound`, until the Engine answers a read again.
    pub(super) fn await_engine(&self, bound: Duration) -> Result<()> {
        let end = Instant::now() + bound;
        let end = self.engine.deadline().map_or(end, |limit| end.min(limit));
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if self.engine.answers(left.min(Duration::from_secs(10))) {
                return Ok(());
            }
            require(
                Instant::now() + Duration::from_secs(1) < end,
                "DEPLOYMENT_ENGINE_UNAVAILABLE",
            )?;
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
