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

impl DeploymentService {
    /// The operation with the Engine's recreated default bridge in place of
    /// the frozen one, in memory only, and whether it was recreated.
    pub(super) fn recovery_operation(&self, operation: &Operation) -> Result<(Operation, bool)> {
        let mut recovered = Operation::open(&self.installation.state, &operation.plan.operation)?;
        let recreated = match &recovered.plan.network_topology {
            Some(topology) => topology.after_engine_restart(&self.engine)?,
            None => None,
        };
        let bridge = recreated.is_some();
        if recreated.is_some() {
            recovered.plan.network_topology = recreated;
        }
        Ok((recovered, bridge))
    }
    /// Fresh bind pins of the original office, with an Engine socket created
    /// again accepted in place of the saved one, and whether it was.
    pub(super) fn recovery_pins(&self, operation: &Operation) -> Result<(crate::pins::Pins, bool)> {
        let pins = crate::pins::Pins::capture(&operation.plan.source)?;
        match pins.matches_reanchored(&operation.plan.bind_identities) {
            Ok(reanchored) => Ok((pins, reanchored)),
            Err(error) => DeploymentError::finalized(Err(error), pins.close()),
        }
    }
    /// `rollback` over the recovery view of the operation.
    pub(super) fn recovery_rollback(&self, operation: &Operation) -> Result<DeploymentStatus> {
        let (operation, _) = self.recovery_operation(operation)?;
        let (pins, _) = self.recovery_pins(&operation)?;
        let result = self.rollback_pinned(&operation, &pins);
        DeploymentError::finalized(result, pins.close())
    }
}
