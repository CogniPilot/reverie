use std::{collections::HashSet, sync::Arc};

use super::startup::{SessionLaunchRoute, SessionStartKind};
use super::stop::{StopPlan, StopRequest};
use crate::live_sessions::{Revision, SessionSelection, SessionSubject};
use crate::terminal_control::TerminalFocusFilter;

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
    selection: SessionSelection,
    owner: Arc<()>,
    transport: Arc<()>,
    mux: Arc<()>,
    sequence: u32,
}

/// The sole in-progress teardown of this session object's transports.
pub(crate) struct PaneStop(TransportCapture);

/// Observation alone cannot drive or release a transport operation.
pub(crate) struct TransportCapture {
    owner: Arc<()>,
    transport_generation: Arc<()>,
    mux: Arc<()>,
    sequence: u32,
}

/// Denies a late callback after replacement or withdrawal. A routine pane
/// inspection can finish on the same binding without retiring a publication.
pub struct TerminalBinding(Revision);

impl TerminalBinding {
    pub(crate) fn current(&self) -> bool {
        self.0.current()
    }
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

/// The one subscription offered to a newly installed client.
pub struct TerminalClientInstallation(Arc<()>);

/// One pending startup clear on the original terminal transport.
pub struct StartupClear(Arc<()>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClientKind {
    Interactive,
    Shell,
    Prompt,
}

struct TerminalClient {
    subscription: Arc<()>,
    installed_from: Arc<()>,
    kind: TerminalClientKind,
    focus: TerminalFocusFilter<u16>,
    exiting: bool,
}

#[derive(Clone, Copy)]
pub enum RestoreTarget {
    SurvivingPane,
    Launch,
}

pub struct RestoreTransport {
    capture: TransportCapture,
    target: RestoreTarget,
    attached: bool,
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
    // Publication must observe withdrawal even without a later subscription.
    binding: Revision,
    // The adapter has installed a client but has not subscribed to it yet.
    // Remember which vacancy it filled for mux delivery and restore.
    staged_from: Option<Arc<()>>,
    // Survives natural exit, but changes on client installation and stop release.
    transport_generation: Arc<()>,
    mux: Arc<()>,
    // Only a confirmed creation or delivered direct fallback can move its
    // own operation to a new binding. Remember at most one such transition.
    adopted_mux: Option<(u32, Arc<()>)>,
    startup_clear: Option<Arc<()>>,
}

impl Lifecycle {
    pub(super) fn replace_mux_binding(&mut self, adopted: bool) {
        self.binding.replace();
        let previous = std::mem::take(&mut self.mux);
        self.adopted_mux = adopted.then_some((self.sequence, previous));
    }

    fn own_mux_or_adoption(&self, original: &Arc<()>) -> bool {
        Arc::ptr_eq(original, &self.mux)
            || self
                .adopted_mux
                .as_ref()
                .is_some_and(|(sequence, previous)| {
                    *sequence == self.sequence && Arc::ptr_eq(original, previous)
                })
    }

    pub(super) fn owner(&self) -> &Arc<()> {
        &self.owner
    }

    pub(super) fn stage_client(&mut self) -> TerminalClientInstallation {
        self.clear_client();
        self.staged_from = Some(std::mem::take(&mut self.transport_generation));
        TerminalClientInstallation(Arc::clone(&self.transport_generation))
    }

    pub(super) fn staged(&self, installation: &TerminalClientInstallation) -> bool {
        self.staged_from.is_some() && Arc::ptr_eq(&self.transport_generation, &installation.0)
    }

    pub(super) fn interactive_binding(&self) -> bool {
        self.phase == Phase::Live
            && self.stopping.is_none()
            && self
                .client
                .as_ref()
                .is_some_and(|client| client.kind == TerminalClientKind::Interactive)
    }

    pub(super) fn bind_client(&mut self, kind: TerminalClientKind) -> TerminalClientObservation {
        self.binding.replace();
        // Startup arms before the first output subscription is installed.
        if self.client.is_some() {
            self.cancel_startup_clear();
        }
        let identity = Arc::new(());
        let previous = std::mem::replace(&mut self.transport_generation, Arc::clone(&identity));
        let installed_from = self.staged_from.take().unwrap_or(previous);
        self.client = Some(TerminalClient {
            subscription: Arc::clone(&identity),
            installed_from,
            kind,
            focus: TerminalFocusFilter::default(),
            exiting: false,
        });
        TerminalClientObservation(identity)
    }

    pub(super) fn clear_client(&mut self) {
        self.binding.replace();
        self.cancel_startup_clear();
        self.staged_from = None;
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

    /// Shutdown withdraws the viewer's callbacks without replacing the transport
    /// generation or the stop authority. Prompt runs still need their own exit.
    pub(super) fn retire_interactive_observer(&mut self) {
        if let Some(client) = &mut self.client
            && client.kind == TerminalClientKind::Interactive
        {
            client.subscription = Arc::new(());
        }
    }

    pub(super) fn client_output_current(&self, claim: &TerminalClientObservation) -> bool {
        self.client_current(claim, false)
    }

    pub(super) fn platform_output(
        &mut self,
        claim: &TerminalClientObservation,
        text: Vec<u16>,
    ) -> Option<Vec<u16>> {
        if !self.client_output_current(claim) {
            return None;
        }
        let client = self.client.as_mut()?;
        Some(
            client
                .focus
                .feed(text, client.kind == TerminalClientKind::Interactive),
        )
    }

    pub(super) fn client_exit_current(&self, claim: &TerminalClientObservation) -> bool {
        self.client_current(claim, true)
    }

    pub(super) fn take_exit_tail(&mut self, claim: &TerminalClientObservation) -> Option<Vec<u16>> {
        if !self.begin_client_exit(claim) {
            return None;
        }
        Some(self.client.as_mut()?.focus.take_pending())
    }

    pub(super) fn begin_client_exit(&mut self, claim: &TerminalClientObservation) -> bool {
        let Some(client) = self.client.as_mut() else {
            return false;
        };
        if client.exiting || !Arc::ptr_eq(&client.subscription, &claim.0) {
            return false;
        }
        client.exiting = true;
        self.binding.replace();
        self.cancel_startup_clear();
        true
    }

    pub(super) fn finish_client_exit(
        &mut self,
        claim: &TerminalClientObservation,
    ) -> Option<TerminalClientKind> {
        if !self.client_exit_current(claim) {
            return None;
        }
        self.binding.replace();
        self.client.take().map(|client| client.kind)
    }

    fn client_current(&self, claim: &TerminalClientObservation, exiting: bool) -> bool {
        self.client.as_ref().is_some_and(|client| {
            client.exiting == exiting && Arc::ptr_eq(&client.subscription, &claim.0)
        })
    }

    pub(super) fn restore_transport(&self, target: RestoreTarget) -> RestoreTransport {
        RestoreTransport {
            capture: self.capture_transport(),
            target,
            attached: self.client.is_some(),
        }
    }

    pub(super) fn direct_slot_available(&self) -> bool {
        self.phase == Phase::Live
            && self.staged_from.is_none()
            && self.client.is_none()
            && !self.in_flight()
            && self.stop_available()
    }

    pub(super) fn restore_transport_original(&self, restore: &RestoreTransport) -> bool {
        self.phase == Phase::Live
            && self.staged_from.is_none()
            && !self.in_flight()
            && self.capture_current(&restore.capture)
            && self.client.is_some() == restore.attached
            && self.client.as_ref().is_none_or(|client| !client.exiting)
    }

    /// A direct PTY binds without a pane permit. A mux launch uses one.
    /// Only the first client installed from the captured generation can publish
    /// history, even if it exits before another client takes the same slot.
    fn launch_ready(&self, original: &TransportCapture) -> bool {
        self.phase == Phase::Live
            && !self.in_flight()
            && Arc::ptr_eq(&self.owner, &original.owner)
            && self.own_mux_or_adoption(&original.mux)
            && (self.sequence == original.sequence
                || original.sequence.checked_add(1) == Some(self.sequence))
            && self.client.as_ref().is_some_and(|client| {
                !client.exiting
                    && Arc::ptr_eq(&client.installed_from, &original.transport_generation)
            })
    }

    pub(super) fn workspace_launch_ready(
        &self,
        original: &TransportCapture,
        route: SessionLaunchRoute,
        kind: SessionStartKind,
    ) -> bool {
        let expected = match kind {
            SessionStartKind::Interactive => TerminalClientKind::Interactive,
            SessionStartKind::Shell => TerminalClientKind::Shell,
        };
        if !self.stop_available()
            || !self
                .client
                .as_ref()
                .is_some_and(|client| !client.exiting && client.kind == expected)
        {
            return false;
        }
        let started = original.sequence.checked_add(1) == Some(self.sequence);
        match route {
            SessionLaunchRoute::Direct => {
                self.sequence == original.sequence && self.launch_ready(original)
            }
            SessionLaunchRoute::Mux => {
                started && self.mux_activation == Some(self.sequence) && self.launch_ready(original)
            }
            SessionLaunchRoute::RetainedPane => {
                started
                    && self.phase == Phase::Live
                    && !self.in_flight()
                    && self.same_binding(original)
            }
        }
    }

    pub(super) fn restore_transport_current(&self, restore: &RestoreTransport) -> bool {
        self.restore_transport_original(restore)
            || (matches!(restore.target, RestoreTarget::Launch)
                && self.launch_ready(&restore.capture))
    }

    pub(super) fn restore_transport_ready(&self, restore: &RestoreTransport) -> bool {
        match restore.target {
            RestoreTarget::SurvivingPane => self.restore_transport_original(restore),
            RestoreTarget::Launch => self.launch_ready(&restore.capture),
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
        self.binding.replace();
        self.cancel_startup_clear();
        true
    }

    pub(super) fn capture_transport(&self) -> TransportCapture {
        TransportCapture {
            owner: Arc::clone(&self.owner),
            transport_generation: Arc::clone(&self.transport_generation),
            mux: Arc::clone(&self.mux),
            sequence: self.sequence,
        }
    }

    pub(super) fn capture_current(&self, capture: &TransportCapture) -> bool {
        self.same_binding(capture) && self.sequence == capture.sequence
    }

    fn same_binding(&self, capture: &TransportCapture) -> bool {
        Arc::ptr_eq(&self.owner, &capture.owner)
            && Arc::ptr_eq(&self.transport_generation, &capture.transport_generation)
            && Arc::ptr_eq(&self.mux, &capture.mux)
    }

    pub(super) fn binding(&self) -> TerminalBinding {
        TerminalBinding(self.binding.clone())
    }

    pub(super) fn bound(&self, binding: &TerminalBinding) -> bool {
        self.binding.same(&binding.0)
    }

    pub(super) fn stop_available(&self) -> bool {
        self.stopping.is_none()
    }

    pub(super) fn begin_stop(&mut self, request: StopRequest) -> Option<PaneStop> {
        if !self.stop_available() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.binding.replace();
        self.stopping = Some(Stopping {
            sequence: self.sequence,
            plan: request.into(),
            stage: StopStage::Admitted,
        });
        Some(PaneStop(self.capture_transport()))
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
        self.binding.replace();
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
        self.binding.replace();
        true
    }

    pub(super) fn in_flight(&self) -> bool {
        !self.active.is_empty()
    }

    pub(super) fn started_at(&self) -> f64 {
        self.started_at
    }

    fn selected(&self, operation: &PaneOperation) -> bool {
        self.phase == Phase::Live
            && Arc::ptr_eq(&self.owner, &operation.owner)
            && self.sequence == operation.sequence
            && self.own_mux_or_adoption(&operation.mux)
            && operation.selection.current()
    }

    pub(super) fn current(&self, operation: &PaneOperation) -> bool {
        self.selected(operation) && self.active.contains(&operation.sequence)
    }

    /// Only the original startup may install its first output subscription.
    /// An intervening client invalidates delivery even if it has already exited.
    pub(super) fn startup_finished(&self, operation: &PaneOperation, attached: bool) -> bool {
        let original = match (&self.staged_from, attached) {
            (Some(previous), true) => previous,
            (None, false) => &self.transport_generation,
            _ => return false,
        };
        self.selected(operation)
            && self.mux_activation == Some(operation.sequence)
            && !self.active.contains(&operation.sequence)
            && self.client.is_none()
            && Arc::ptr_eq(&operation.transport, original)
    }

    pub(super) fn claim_mux_activation(&mut self, operation: &PaneOperation) -> bool {
        if !self.current(operation) || self.mux_activation == Some(operation.sequence) {
            return false;
        }
        self.mux_activation = Some(operation.sequence);
        true
    }

    pub(super) fn begin(&mut self, subject: &SessionSubject) -> Option<PaneOperation> {
        if self.phase != Phase::Live {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.active.insert(self.sequence);
        Some(PaneOperation {
            selection: subject.select(),
            owner: Arc::clone(&self.owner),
            transport: Arc::clone(&self.transport_generation),
            mux: Arc::clone(&self.mux),
            sequence: self.sequence,
        })
    }

    pub(super) fn finish(&mut self, operation: &PaneOperation, at: f64) -> bool {
        if !Arc::ptr_eq(&self.owner, &operation.owner) || !self.active.remove(&operation.sequence) {
            return false;
        }
        // Retire even a superseded permit, but only its original live
        // selection can publish a start time or trigger a model refresh.
        if !self.selected(operation) {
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
    fn only_one_subscription_can_consume_the_original_client_installation() {
        let mut lifecycle = Lifecycle::default();
        let first = lifecycle.stage_client();
        assert!(lifecycle.staged(&first));
        assert!(!Lifecycle::default().staged(&first));
        let second = lifecycle.stage_client();
        assert!(!lifecycle.staged(&first));
        assert!(lifecycle.staged(&second));
        lifecycle.bind_client(TerminalClientKind::Interactive);
        assert!(!lifecycle.staged(&second));
        let withdrawn = lifecycle.stage_client();
        lifecycle.clear_client();
        assert!(!lifecycle.staged(&withdrawn));
    }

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
    fn callback_observations_do_not_survive_a_short_lived_client_or_pane() {
        let mut state = Lifecycle::default();
        let empty = state.binding();
        assert!(state.bound(&empty));
        assert!(!Lifecycle::default().bound(&empty));
        state.stage_client();
        state.clear_client();
        assert!(!state.bound(&empty));
        let vacant = state.binding();
        state.replace_mux_binding(false);
        assert!(!state.bound(&vacant));
        state.stage_client();
        let pending = state.binding();
        let client = state.bind_client(TerminalClientKind::Shell);
        assert!(!state.bound(&pending));
        let attached = state.binding();
        assert!(state.bound(&attached));
        assert!(state.begin_client_exit(&client));
        assert!(state.finish_client_exit(&client).is_some());
        assert!(!state.bound(&attached));
    }

    #[test]
    fn installing_a_client_revokes_the_vacancy_before_subscription() {
        let mut state = Lifecycle::default();
        let original = state.capture_transport();
        let restore = state.restore_transport(RestoreTarget::Launch);
        state.stage_client();
        assert!(!state.capture_current(&original));
        assert!(!state.direct_slot_available());
        assert!(!state.restore_transport_ready(&restore));
        state.clear_client();
        assert!(state.direct_slot_available());
        assert!(!state.capture_current(&original));
        state.stage_client();
        state.bind_client(TerminalClientKind::Shell);
        assert!(!state.restore_transport_ready(&restore));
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
        assert!(!lifecycle.restore_transport_ready(&surviving));
        assert_eq!(
            lifecycle.finish_client_exit(&original),
            Some(TerminalClientKind::Interactive)
        );
        assert!(!lifecycle.restore_transport_ready(&launch));
        lifecycle.stage_client();
        assert!(!lifecycle.restore_transport_ready(&launch));
        let replacement = lifecycle.bind_client(TerminalClientKind::Interactive);
        assert!(lifecycle.restore_transport_ready(&launch));
        assert!(!lifecycle.restore_transport_original(&launch));
        assert!(!lifecycle.restore_transport_ready(&surviving));
        assert!(lifecycle.begin_client_exit(&replacement));
        assert!(!lifecycle.restore_transport_ready(&launch));
        lifecycle.clear_client();
        lifecycle.bind_client(TerminalClientKind::Shell);
        assert!(!lifecycle.restore_transport_current(&launch));
        assert!(!lifecycle.restore_transport_ready(&launch));
        let fresh = lifecycle.restore_transport(RestoreTarget::SurvivingPane);
        assert!(lifecycle.restore_transport_ready(&fresh));
        assert!(lifecycle.stop());
        assert!(!lifecycle.restore_transport_ready(&fresh));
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
        assert!(
            lifecycle
                .begin(&crate::live_sessions::SessionSubject::fixture())
                .is_none()
        );
        assert!(!Lifecycle::default().finish_stop(&original));
        assert!(lifecycle.stop_current(&original));
        assert!(lifecycle.finish_stop(&original));
        let retry = lifecycle.begin_stop(request).unwrap();
        assert!(!lifecycle.finish_stop(&original));
        assert!(lifecycle.stop_current(&retry));
    }

    #[test]
    fn only_the_original_platform_reader_can_drain_its_focus_filter() {
        let mut state = Lifecycle::default();
        let retired = state.bind_client(TerminalClientKind::Interactive);
        let text = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            state.platform_output(&retired, text("\x0c\x1b[")),
            Some(Vec::new())
        );
        let next = state.bind_client(TerminalClientKind::Shell);
        assert_eq!(state.take_exit_tail(&retired), None);
        assert_eq!(state.platform_output(&retired, text("stale")), None);
        assert_eq!(
            state.platform_output(&next, text("O\x0c\x1b[")),
            Some(text("O\x0c"))
        );
        assert_eq!(state.take_exit_tail(&next), Some(text("\x1b[")));
        assert!(state.client_exit_current(&next));
        assert_eq!(state.take_exit_tail(&next), None);
        assert_eq!(state.platform_output(&next, text("late")), None);
        let latest = state.bind_client(TerminalClientKind::Prompt);
        assert!(!state.client_exit_current(&next));
        assert!(state.client_output_current(&latest));
    }

    #[test]
    fn shutdown_retires_interactive_observations_without_replacing_the_transport() {
        let mut state = Lifecycle::default();
        let claim = state.bind_client(TerminalClientKind::Interactive);
        let capture = state.capture_transport();
        let binding = state.binding();
        state.retire_interactive_observer();
        assert!(!state.client_output_current(&claim));
        assert!(state.platform_output(&claim, vec![65]).is_none());
        assert!(!state.begin_client_exit(&claim));
        assert!(state.interactive_binding());
        assert!(state.bound(&binding));
        assert!(state.capture_current(&capture));
        assert!(state.stop_available());

        let next = state.bind_client(TerminalClientKind::Interactive);
        assert!(state.client_output_current(&next));
        assert!(!state.client_output_current(&claim));
        let prompt = state.bind_client(TerminalClientKind::Prompt);
        state.retire_interactive_observer();
        assert!(state.begin_client_exit(&prompt));
        assert_eq!(
            state.finish_client_exit(&prompt),
            Some(TerminalClientKind::Prompt)
        );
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
