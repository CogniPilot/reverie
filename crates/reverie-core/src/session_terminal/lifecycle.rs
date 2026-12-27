use std::{collections::HashSet, sync::Arc};

use super::stop::{StopPlan, StopRequest};

#[derive(Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Live,
    Closing,
    Stopped,
}

/// One admitted start, attach or restart on this exact session object.
#[derive(Clone)]
pub struct PaneOperation {
    owner: Arc<()>,
    sequence: u32,
}

/// The sole in-progress teardown of this session object's transports.
pub(crate) struct PaneStop(StopCapture);

/// Observation alone cannot drive or release an active stop.
pub(crate) struct StopCapture {
    owner: Arc<()>,
    transport_generation: Arc<()>,
    sequence: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StopStage {
    Admitted,
    Client,
    Mux,
    Settled,
}

struct Stopping {
    sequence: u32,
    plan: StopPlan,
    stage: StopStage,
}

/// The output and exit subscription for one installed terminal client.
pub struct TerminalClientObservation(Arc<()>);

/// One pending startup clear on the original terminal transport.
pub struct StartupClear(Arc<()>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClientKind {
    Interactive,
    Shell,
    Prompt,
}

struct TerminalClient {
    identity: Arc<()>,
    kind: TerminalClientKind,
    exiting: bool,
}

#[derive(Clone, Copy)]
pub enum RestoreTarget {
    SurvivingPane,
    Launch,
}

pub struct RestoreTransport {
    owner: Arc<()>,
    target: RestoreTarget,
    prior_client: Option<Arc<()>>,
}

#[derive(Default)]
pub(super) struct Lifecycle {
    phase: Phase,
    owner: Arc<()>,
    active: HashSet<u32>,
    mux_activation: Option<u32>,
    stopping: Option<Stopping>,
    sequence: u32,
    started_at: f64,
    client: Option<TerminalClient>,
    // Survives natural exit, but changes on client installation and stop release.
    transport_generation: Arc<()>,
    startup_clear: Option<Arc<()>>,
}

impl Lifecycle {
    pub(super) fn owner(&self) -> &Arc<()> {
        &self.owner
    }

    pub(super) fn bind_client(&mut self, kind: TerminalClientKind) -> TerminalClientObservation {
        // Startup arms before the first output subscription is installed.
        if self.client.is_some() {
            self.cancel_startup_clear();
        }
        let identity = Arc::new(());
        self.transport_generation = Arc::clone(&identity);
        self.client = Some(TerminalClient {
            identity: Arc::clone(&identity),
            kind,
            exiting: false,
        });
        TerminalClientObservation(identity)
    }

    pub(super) fn clear_client(&mut self) {
        self.cancel_startup_clear();
        self.client = None;
    }

    pub(super) fn arm_startup_clear(&mut self) -> Option<StartupClear> {
        if self.phase != Phase::Live {
            return None;
        }
        let ticket = Arc::new(());
        self.startup_clear = Some(Arc::clone(&ticket));
        Some(StartupClear(ticket))
    }

    pub(super) fn finish_startup_clear(
        &mut self,
        ticket: &StartupClear,
        ready: bool,
    ) -> Option<bool> {
        if !self
            .startup_clear
            .as_ref()
            .is_some_and(|armed| Arc::ptr_eq(armed, &ticket.0))
        {
            return None;
        }
        self.cancel_startup_clear();
        Some(ready && self.phase == Phase::Live)
    }

    pub(super) fn cancel_startup_clear(&mut self) {
        self.startup_clear = None;
    }

    pub(super) fn client_output_current(&self, claim: &TerminalClientObservation) -> bool {
        self.client_current(claim, false)
    }

    pub(super) fn begin_client_exit(&mut self, claim: &TerminalClientObservation) -> bool {
        let Some(client) = self.client.as_mut() else {
            return false;
        };
        if client.exiting || !Arc::ptr_eq(&client.identity, &claim.0) {
            return false;
        }
        client.exiting = true;
        self.cancel_startup_clear();
        true
    }

    pub(super) fn finish_client_exit(
        &mut self,
        claim: &TerminalClientObservation,
    ) -> Option<TerminalClientKind> {
        if !self.client_current(claim, true) {
            return None;
        }
        self.client.take().map(|client| client.kind)
    }

    fn client_current(&self, claim: &TerminalClientObservation, exiting: bool) -> bool {
        self.client.as_ref().is_some_and(|client| {
            client.exiting == exiting && Arc::ptr_eq(&client.identity, &claim.0)
        })
    }

    pub(super) fn restore_transport(&self, target: RestoreTarget) -> RestoreTransport {
        RestoreTransport {
            owner: Arc::clone(&self.owner),
            target,
            prior_client: self
                .client
                .as_ref()
                .map(|client| Arc::clone(&client.identity)),
        }
    }

    pub(super) fn restore_transport_current(&self, restore: &RestoreTransport) -> bool {
        self.phase == Phase::Live && Arc::ptr_eq(&self.owner, &restore.owner)
    }

    pub(super) fn restore_transport_ready(&self, restore: &RestoreTransport) -> bool {
        self.restore_transport_current(restore)
            && match restore.target {
                RestoreTarget::SurvivingPane => true,
                RestoreTarget::Launch => self.client.as_ref().is_some_and(|client| {
                    !client.exiting
                        && restore
                            .prior_client
                            .as_ref()
                            .is_none_or(|prior| !Arc::ptr_eq(prior, &client.identity))
                }),
            }
    }

    pub(super) fn stopped(&self) -> bool {
        self.phase == Phase::Stopped
    }

    pub(super) fn stop(&mut self) -> bool {
        if self.stopped() {
            return false;
        }
        self.phase = Phase::Stopped;
        self.cancel_startup_clear();
        true
    }

    pub(super) fn capture_stop(&self) -> StopCapture {
        StopCapture {
            owner: Arc::clone(&self.owner),
            transport_generation: Arc::clone(&self.transport_generation),
            sequence: self.sequence,
        }
    }

    pub(super) fn capture_current(&self, capture: &StopCapture) -> bool {
        Arc::ptr_eq(&self.owner, &capture.owner)
            && Arc::ptr_eq(&self.transport_generation, &capture.transport_generation)
            && self.sequence == capture.sequence
    }

    pub(super) fn stop_available(&self) -> bool {
        self.stopping.is_none()
    }

    pub(super) fn begin_stop(&mut self, request: StopRequest) -> Option<PaneStop> {
        if !self.stop_available() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.stopping = Some(Stopping {
            sequence: self.sequence,
            plan: request.into(),
            stage: StopStage::Admitted,
        });
        Some(PaneStop(self.capture_stop()))
    }

    pub(super) fn stop_current(&self, claim: &PaneStop) -> bool {
        self.capture_current(&claim.0) && self.owns_stop(claim)
    }

    fn owns_stop(&self, claim: &PaneStop) -> bool {
        Arc::ptr_eq(&self.owner, &claim.0.owner)
            && self
                .stopping
                .as_ref()
                .is_some_and(|active| active.sequence == claim.0.sequence)
    }

    pub(super) fn advance_stop(
        &mut self,
        claim: &PaneStop,
        previous: StopStage,
        next: StopStage,
    ) -> Option<StopPlan> {
        if !self.stop_current(claim) {
            return None;
        }
        let active = self.stopping.as_mut()?;
        if active.stage != previous {
            return None;
        }
        active.stage = next;
        Some(active.plan)
    }

    pub(super) fn finish_stop(&mut self, claim: &PaneStop) -> bool {
        // Revocation forbids further effects, but the original caller must still
        // release its slot so recovery can reserve a new stop.
        if !self.owns_stop(claim) {
            return false;
        }
        self.stopping = None;
        // A request captured while this stop was pending must not become
        // eligible for a retry when the slot is released.
        self.transport_generation = Arc::new(());
        true
    }

    pub(super) fn closing(&self) -> bool {
        self.phase == Phase::Closing
    }

    pub(super) fn mark_closing(&mut self, closing: bool) -> bool {
        if self.stopped() || self.closing() == closing {
            return false;
        }
        self.phase = if closing { Phase::Closing } else { Phase::Live };
        true
    }

    pub(super) fn in_flight(&self) -> bool {
        !self.active.is_empty()
    }

    pub(super) fn started_at(&self) -> f64 {
        self.started_at
    }

    pub(super) fn current(&self, operation: &PaneOperation) -> bool {
        self.phase == Phase::Live
            && Arc::ptr_eq(&self.owner, &operation.owner)
            && self.sequence == operation.sequence
            && self.active.contains(&operation.sequence)
    }

    pub(super) fn claim_mux_activation(&mut self, operation: &PaneOperation) -> bool {
        if !self.current(operation) || self.mux_activation == Some(operation.sequence) {
            return false;
        }
        self.mux_activation = Some(operation.sequence);
        true
    }

    pub(super) fn begin(&mut self) -> Option<PaneOperation> {
        if self.phase != Phase::Live {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.active.insert(self.sequence);
        Some(PaneOperation {
            owner: Arc::clone(&self.owner),
            sequence: self.sequence,
        })
    }

    pub(super) fn finish(&mut self, operation: &PaneOperation, at: f64) -> bool {
        if !Arc::ptr_eq(&self.owner, &operation.owner) || !self.active.remove(&operation.sequence) {
            return false;
        }
        if self.stopped() {
            return false;
        }
        self.started_at = at;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::stop::{StopClient, StopRequest, StopTarget};
    use super::{Lifecycle, RestoreTarget, TerminalClientKind};

    #[test]
    fn startup_clear_is_single_use_and_preserves_the_initial_client_bind() {
        let mut lifecycle = Lifecycle::default();
        let watch = lifecycle.arm_startup_clear().unwrap();
        lifecycle.bind_client(TerminalClientKind::Interactive);
        assert_eq!(
            Lifecycle::default().finish_startup_clear(&watch, true),
            None
        );
        assert_eq!(lifecycle.finish_startup_clear(&watch, true), Some(true));
        assert_eq!(lifecycle.finish_startup_clear(&watch, true), None);
        let expired = lifecycle.arm_startup_clear().unwrap();
        assert_eq!(lifecycle.finish_startup_clear(&expired, false), Some(false));
        assert_eq!(lifecycle.finish_startup_clear(&expired, true), None);
    }

    #[test]
    fn startup_clear_is_revoked_by_replacement_exit_cancel_and_stop() {
        let mut lifecycle = Lifecycle::default();
        lifecycle.bind_client(TerminalClientKind::Interactive);
        let old = lifecycle.arm_startup_clear().unwrap();
        let replacement = lifecycle.bind_client(TerminalClientKind::Interactive);
        let active = lifecycle.arm_startup_clear().unwrap();
        assert_eq!(lifecycle.finish_startup_clear(&old, true), None);
        assert!(lifecycle.begin_client_exit(&replacement));
        assert_eq!(lifecycle.finish_startup_clear(&active, true), None);
        let canceled = lifecycle.arm_startup_clear().unwrap();
        lifecycle.cancel_startup_clear();
        assert_eq!(lifecycle.finish_startup_clear(&canceled, true), None);
        let stopped = lifecycle.arm_startup_clear().unwrap();
        assert!(lifecycle.stop());
        assert_eq!(lifecycle.finish_startup_clear(&stopped, true), None);
        assert!(lifecycle.arm_startup_clear().is_none());
    }

    #[test]
    fn restore_requires_the_original_transport_and_a_new_client_for_launch() {
        let mut lifecycle = Lifecycle::default();
        let original = lifecycle.bind_client(TerminalClientKind::Interactive);
        let launch = lifecycle.restore_transport(RestoreTarget::Launch);
        let surviving = lifecycle.restore_transport(RestoreTarget::SurvivingPane);
        assert!(!Lifecycle::default().restore_transport_ready(&surviving));
        assert!(lifecycle.restore_transport_ready(&surviving));
        assert!(!lifecycle.restore_transport_ready(&launch));
        assert!(lifecycle.begin_client_exit(&original));
        assert_eq!(
            lifecycle.finish_client_exit(&original),
            Some(TerminalClientKind::Interactive)
        );
        assert!(!lifecycle.restore_transport_ready(&launch));
        let replacement = lifecycle.bind_client(TerminalClientKind::Interactive);
        assert!(lifecycle.restore_transport_ready(&launch));
        assert!(lifecycle.begin_client_exit(&replacement));
        assert!(!lifecycle.restore_transport_ready(&launch));
        assert!(lifecycle.stop());
        assert!(!lifecycle.restore_transport_ready(&surviving));
    }

    #[test]
    fn a_stop_claim_blocks_overlap_and_cannot_release_a_later_stop() {
        let mut lifecycle = Lifecycle::default();
        let request = StopRequest {
            client: StopClient::Absent,
            target: StopTarget::Direct,
        };
        let original = lifecycle.begin_stop(request).unwrap();
        assert!(lifecycle.stop());
        assert!(lifecycle.begin_stop(request).is_none());
        assert!(lifecycle.begin().is_none());
        assert!(!Lifecycle::default().finish_stop(&original));
        assert!(lifecycle.stop_current(&original));
        assert!(lifecycle.finish_stop(&original));
        let retry = lifecycle.begin_stop(request).unwrap();
        assert!(!lifecycle.finish_stop(&original));
        assert!(lifecycle.stop_current(&retry));
    }

    #[test]
    fn client_exit_cannot_settle_a_replacement_during_final_output() {
        let mut lifecycle = Lifecycle::default();
        let original = lifecycle.bind_client(TerminalClientKind::Interactive);
        let foreign = Lifecycle::default().bind_client(TerminalClientKind::Shell);
        assert!(lifecycle.client_output_current(&original));
        assert!(!lifecycle.begin_client_exit(&foreign));
        assert!(lifecycle.finish_client_exit(&original).is_none());
        assert!(lifecycle.begin_client_exit(&original));
        assert!(!lifecycle.client_output_current(&original));
        assert!(!lifecycle.begin_client_exit(&original));

        lifecycle.clear_client();
        let replacement = lifecycle.bind_client(TerminalClientKind::Shell);
        assert!(lifecycle.finish_client_exit(&original).is_none());
        assert!(lifecycle.client_output_current(&replacement));
        assert!(lifecycle.stop());
        assert!(lifecycle.begin_client_exit(&replacement));
        assert_eq!(
            lifecycle.finish_client_exit(&replacement),
            Some(TerminalClientKind::Shell)
        );
        assert!(lifecycle.finish_client_exit(&replacement).is_none());
        assert!(!lifecycle.client_output_current(&replacement));
    }
}
