//! Lifecycle policy of one Office session's pane and disposable viewer.
use std::collections::HashSet;

use crate::terminal_control::LiveTerminalFilter;
use crate::terminal_input_receipts::InputSubject;
use crate::terminal_input_receipts::watermarks::InputWatermarks;
use crate::terminal_pane::{CleanExitCandidate, PaneExit, can_observe_exit};
pub mod boxed_viewer;
mod composer_custody;
pub mod context;
pub mod conversation;
mod crash_loop;
pub mod dialog;
pub mod first_run_receipts;
pub mod input;
mod launch_settle;
mod lifecycle;
pub mod live_status;
pub mod mux_restart;
pub mod mux_startup;
mod mux_writes;
pub mod office_text;
mod pane_reads;
pub mod provider;
pub mod runtime;
pub mod sizing;
pub mod startup;
mod stop;
mod submit_verification;
mod viewer_probe;
mod viewer_reconnect;
pub use composer_custody::{CapacityComposerWrite, ComposerHold};
use input::{InputAuthority, InputIdentity};
pub use launch_settle::{LaunchSettle, LaunchSettleOutcome};
use lifecycle::StopStage;
pub use lifecycle::{
    PaneOperation, RestoreTarget, RestoreTransport, StartupClear, TerminalBinding,
    TerminalClientInstallation, TerminalClientKind, TerminalClientObservation,
};
pub(crate) use lifecycle::{PaneStop, TransportCapture};
pub use mux_writes::MuxWrite;
use pane_reads::ScreenReads;
pub use pane_reads::{
    PaneEndObservation, PaneEndResult, PaneInspection, PaneInspectionResult, PaneScreenRead,
    PaneScreenReadStart,
};
pub(crate) use stop::StopTarget;
pub use stop::{StopClient, StopClientEffect, StopMuxEffect, StopMuxObservation};
pub(crate) use stop::{StopMuxOutcome, StopRequest};
pub use submit_verification::SubmitVerification;
pub use viewer_probe::{
    VIEWER_POLL_MS, ViewerProbe, ViewerProbeMode, ViewerProbeOutcome, ViewerProbeStep,
};

pub use viewer_reconnect::{ViewerReconnect, ViewerReconnectAction};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanePlacement {
    Local,
    Worker,
    Remote,
    Docker,
}

impl PanePlacement {
    pub fn select(docker: bool, remote: bool, worker_socket: bool) -> Self {
        if docker {
            Self::Docker
        } else if remote {
            Self::Remote
        } else if worker_socket {
            Self::Worker
        } else {
            Self::Local
        }
    }

    fn has_repairable_viewer(self, docker_continuation: bool) -> bool {
        self == Self::Worker || (self == Self::Docker && docker_continuation)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeHealth {
    Unknown,
    Dead,
    Disconnected,
}

pub struct ClientExit {
    pub kind: TerminalClientKind,
    pub breaker_count: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ViewerInput {
    Open,
    Held,
    InspectionRequested,
}

impl ViewerInput {
    fn from_hold(hold: bool) -> Self {
        if hold { Self::Held } else { Self::Open }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneRouting {
    Direct,
    Mux,
}

pub struct SessionTerminal {
    placement: PanePlacement,
    routing: PaneRouting,
    discovered: bool,
    exit: Option<PaneExit>,
    attempted_clean_exits: HashSet<u64>,
    input: ViewerInput,
    unconfirmed_input: bool,
    client_lost: bool,
    lifecycle: lifecycle::Lifecycle,
    live_status: live_status::LiveStatus,
    crash_loop: crash_loop::CrashLoop,
    launch_settle: Option<launch_settle::ArmedLaunch>,
    epoch: Option<u32>,
    screen_reads: ScreenReads,
    input_watermarks: InputWatermarks,
    input_authority: InputAuthority,
    mux_writes: mux_writes::MuxWrites,
    composer_custody: composer_custody::ComposerCustody,
    office_composer: office_text::OfficeComposerState,
    provider: provider::Recovery,
    employee_recovery: crate::employee_recovery::SessionRecovery,
    output: LiveTerminalFilter,
    sizing: sizing::TerminalSizing,
    context: context::ContextReset,
    compaction: Option<context::Compaction>,
    submission: context::Submission,
    submit_verification: Option<submit_verification::SubmitSlot>,
}

impl SessionTerminal {
    #[cfg(test)]
    pub(crate) fn test_mux() -> Self {
        Self::with_routing(PanePlacement::Local, false, false, false, PaneRouting::Mux)
    }

    pub fn new(
        placement: PanePlacement,
        discovered: bool,
        docker_continuation: bool,
        restored_hold: bool,
    ) -> Self {
        Self::with_routing(
            placement,
            discovered,
            docker_continuation,
            restored_hold,
            PaneRouting::Direct,
        )
    }

    pub fn with_routing(
        placement: PanePlacement,
        discovered: bool,
        docker_continuation: bool,
        restored_hold: bool,
        routing: PaneRouting,
    ) -> Self {
        Self {
            placement,
            routing,
            discovered,
            exit: None,
            attempted_clean_exits: HashSet::new(),
            input: ViewerInput::from_hold(
                restored_hold && placement.has_repairable_viewer(docker_continuation),
            ),
            unconfirmed_input: false,
            client_lost: false,
            lifecycle: lifecycle::Lifecycle::default(),
            live_status: live_status::LiveStatus::default(),
            crash_loop: crash_loop::CrashLoop::default(),
            launch_settle: None,
            epoch: Some(0),
            screen_reads: ScreenReads::default(),
            input_watermarks: InputWatermarks::default(),
            input_authority: InputAuthority::default(),
            mux_writes: mux_writes::MuxWrites::default(),
            composer_custody: composer_custody::ComposerCustody::default(),
            office_composer: office_text::OfficeComposerState::default(),
            provider: provider::Recovery::default(),
            employee_recovery: crate::employee_recovery::SessionRecovery::default(),
            output: LiveTerminalFilter::default(),
            sizing: sizing::TerminalSizing::default(),
            context: context::ContextReset::default(),
            compaction: None,
            submission: context::Submission::default(),
            submit_verification: None,
        }
    }

    pub fn context_reset(&self) -> context::ContextReset {
        self.context
    }

    pub fn note_context_reset(&mut self, cause: context::ResetCause, now: f64) {
        self.context.record(cause, now);
    }

    pub fn input_watermarks(&self) -> &InputWatermarks {
        &self.input_watermarks
    }

    pub fn input_watermarks_mut(&mut self) -> &mut InputWatermarks {
        &mut self.input_watermarks
    }

    pub fn capture_input(&mut self, identity: Option<InputIdentity>) -> InputSubject {
        self.input_authority.capture(identity)
    }

    pub fn begin_mux_write(&mut self) -> MuxWrite {
        self.mux_writes.begin()
    }

    pub fn finish_mux_write(&mut self, write: &MuxWrite) {
        self.mux_writes.finish(write);
    }

    pub fn mux_writing(&self) -> bool {
        self.mux_writes.active()
    }

    pub fn has_other_mux_writes(
        &self,
        original: Option<&MuxWrite>,
        enter: Option<&MuxWrite>,
    ) -> bool {
        self.mux_writes.has_other(original, enter)
    }

    pub fn admits_input(
        &mut self,
        original: &InputSubject,
        identity: Option<InputIdentity>,
    ) -> bool {
        self.input_authority.current(original, identity)
            && !self.input_effect_held()
            && !self.closing()
            && !self.stopped()
    }

    pub fn output_filter(&self) -> &LiveTerminalFilter {
        &self.output
    }

    pub fn output_filter_mut(&mut self) -> &mut LiveTerminalFilter {
        &mut self.output
    }

    pub fn sizing_mut(&mut self) -> &mut sizing::TerminalSizing {
        &mut self.sizing
    }

    pub fn worker_backed(&self) -> bool {
        self.placement == PanePlacement::Worker
    }

    pub fn uses_mux(&self) -> bool {
        self.routing == PaneRouting::Mux
    }

    pub(crate) fn bind_boxed_viewer(&mut self) -> bool {
        if self.placement != PanePlacement::Docker || !self.lifecycle.direct_slot_available() {
            return false;
        }
        self.routing = PaneRouting::Mux;
        true
    }

    pub fn transport_scope(&self) -> bool {
        self.placement != PanePlacement::Local
    }

    pub fn health(&self) -> RuntimeHealth {
        match (
            self.exit.is_some() || self.client_lost,
            self.transport_scope(),
        ) {
            (false, _) => RuntimeHealth::Unknown,
            (true, true) => RuntimeHealth::Disconnected,
            (true, false) => RuntimeHealth::Dead,
        }
    }

    pub fn exit(&self) -> Option<PaneExit> {
        self.exit
    }

    pub fn can_observe_exit(&self, has_pane: bool) -> bool {
        can_observe_exit(
            has_pane,
            self.discovered,
            self.placement == PanePlacement::Remote,
            self.placement == PanePlacement::Docker,
        )
    }

    pub fn record_exit(&mut self, has_pane: bool, next: Option<PaneExit>) -> bool {
        // A missing report cannot declare a held viewer available.
        if self.input_held() && next.is_none() {
            return false;
        }
        let next = if self.can_observe_exit(has_pane) {
            next
        } else {
            None
        };
        if self.exit == next {
            return false;
        }
        self.exit = next;
        if next.is_some() {
            self.provider.invalidate();
        }
        true
    }

    pub fn input_held(&self) -> bool {
        self.input != ViewerInput::Open
    }

    pub fn unconfirmed_input_held(&self) -> bool {
        self.unconfirmed_input
    }

    /// Record a possibly issued input for this session and retire its deferred
    /// submit. An attachment or a health observation supplies no write receipt.
    pub fn hold_unconfirmed_input(&mut self) -> bool {
        if std::mem::replace(&mut self.unconfirmed_input, true) {
            return false;
        }
        self.discard_submit_verification();
        true
    }

    pub fn input_recovery_held(&self) -> bool {
        self.employee_recovery.held()
            || self.composer_held_for_recovery()
            || self.unconfirmed_input_held()
    }

    pub fn input_effect_held(&self) -> bool {
        self.input_held() || self.input_recovery_held()
    }

    pub fn inspection_requested(&self) -> bool {
        self.input == ViewerInput::InspectionRequested
    }

    pub fn client_lost(&self) -> bool {
        self.client_lost
    }

    pub fn live_status(&self) -> &live_status::LiveStatus {
        &self.live_status
    }

    pub fn live_status_mut(&mut self) -> &mut live_status::LiveStatus {
        &mut self.live_status
    }

    pub fn hold_viewer(&mut self) {
        self.input = ViewerInput::Held;
    }

    pub fn request_inspection(&mut self) {
        if self.input_held() {
            self.input = ViewerInput::InspectionRequested;
        }
    }

    /// The adapter has verified the exact new attachment and published it.
    pub fn viewer_attached(&mut self) {
        self.input = ViewerInput::Open;
        self.client_lost = false;
    }

    fn record_client_exit(&mut self, docker_continuation: bool, has_pane: bool) {
        if !self.stopped() && has_pane && self.placement.has_repairable_viewer(docker_continuation)
        {
            self.client_lost = true;
        }
    }

    /// Report each newly blocked interactive session once, independently of
    /// whether the exited client was itself a disposable viewer.
    fn record_interactive_exit(
        &mut self,
        docker_continuation: bool,
        has_pane: bool,
        exit_code: i32,
        monotonic: f64,
    ) -> Option<u32> {
        self.cancel_launch_settle();
        self.record_client_exit(docker_continuation, has_pane);
        let blocked = if self.closing() || self.stopped() {
            None
        } else {
            self.crash_loop.record_exit(exit_code, monotonic)
        };
        self.live_status.client_exited(self.crash_loop.blocked());
        blocked
    }

    pub fn respawn_blocked(&self) -> bool {
        self.crash_loop.blocked()
    }

    pub fn reset_respawn_breaker(&mut self) {
        self.crash_loop = crash_loop::CrashLoop::default();
    }

    /// A confirmed owner recovery allows the repaired pane to be attached.
    /// Keep the earlier crash history until the owner requests a full reset.
    fn reopen_recovered_pane(&mut self) {
        self.crash_loop.reopen();
    }

    pub fn reset_pane(&mut self, hold_input: bool) {
        self.exit = None;
        self.input = ViewerInput::from_hold(hold_input);
        self.client_lost = false;
        self.cancel_launch_settle();
        self.invalidate_observations();
    }

    pub fn closing(&self) -> bool {
        self.lifecycle.closing()
    }

    pub fn mark_closing(&mut self, closing: bool) {
        if self.lifecycle.mark_closing(closing) {
            self.cancel_launch_settle();
            self.invalidate_observations();
        }
    }

    pub fn stopped(&self) -> bool {
        self.lifecycle.stopped()
    }

    /// Irrevocably retire this session object's input and observation authority.
    pub fn mark_stopped(&mut self) {
        if self.lifecycle.stop() {
            self.compaction = None;
            self.cancel_launch_settle();
            self.input_authority.revoke();
            self.invalidate_observations();
        }
    }

    pub(crate) fn stop_available(&self) -> bool {
        self.lifecycle.stop_available()
    }

    pub(crate) fn owns_candidate_transport(&self) -> bool {
        !self.transport_scope()
            && !self.discovered
            && !self.unconfirmed_input_held()
            && !self.employee_recovery.held()
    }

    pub(crate) fn capture_transport(&self) -> TransportCapture {
        self.lifecycle.capture_transport()
    }

    pub(crate) fn capture_current(&self, capture: &TransportCapture) -> bool {
        self.lifecycle.capture_current(capture)
    }

    pub(crate) fn begin_stop(&mut self, request: StopRequest) -> Option<PaneStop> {
        let claim = self.lifecycle.begin_stop(request)?;
        self.mark_stopped();
        Some(claim)
    }

    pub(crate) fn stop_current(&self, claim: &PaneStop) -> bool {
        self.lifecycle.stop_current(claim)
    }

    pub(crate) fn take_stop_client(&mut self, claim: &PaneStop) -> Option<StopClientEffect> {
        Some(
            self.lifecycle
                .advance_stop(claim, StopStage::Admitted, StopStage::Client)?
                .client,
        )
    }

    pub(crate) fn settle_stop_client(&mut self, claim: &PaneStop) -> Option<StopMuxEffect> {
        let plan = self
            .lifecycle
            .advance_stop(claim, StopStage::Client, StopStage::Mux)?;
        self.live_status.console_stopped(plan.kill_pane);
        Some(plan.mux)
    }

    pub(crate) fn settle_stop_mux(
        &mut self,
        claim: &PaneStop,
        observation: StopMuxObservation,
    ) -> Option<StopMuxOutcome> {
        let plan = self
            .lifecycle
            .advance_stop(claim, StopStage::Mux, StopStage::Settled)?;
        Some(plan.mux.settled(observation))
    }

    pub(crate) fn finish_stop(&mut self, claim: &PaneStop) -> bool {
        self.lifecycle.finish_stop(claim)
    }

    /// Record the change of transport before returning control to the event loop.
    pub fn stage_client(&mut self) -> TerminalClientInstallation {
        self.input_authority.client_changed();
        self.lifecycle.stage_client()
    }

    pub fn subscribe_client(
        &mut self,
        installation: &TerminalClientInstallation,
        kind: TerminalClientKind,
    ) -> Option<TerminalClientObservation> {
        self.lifecycle
            .staged(installation)
            .then(|| self.bind_client(kind))
    }

    /// Reconnecting a bound viewer, including while draining its last
    /// output, requires a new slot. A first attachment retains its grant.
    pub fn can_rebind_interactive_client(&self) -> bool {
        self.lifecycle.interactive_binding()
    }

    pub fn bind_client(&mut self, kind: TerminalClientKind) -> TerminalClientObservation {
        self.output.discard_partial();
        self.lifecycle.bind_client(kind)
    }

    pub fn restore_transport(&self, target: RestoreTarget) -> RestoreTransport {
        self.lifecycle.restore_transport(target)
    }

    pub fn restore_transport_original(&self, restore: &RestoreTransport) -> bool {
        self.lifecycle.restore_transport_original(restore)
    }

    pub fn restore_transport_current(&self, restore: &RestoreTransport) -> bool {
        self.lifecycle.restore_transport_current(restore)
    }

    pub fn restore_transport_ready(&self, restore: &RestoreTransport) -> bool {
        self.lifecycle.restore_transport_ready(restore)
    }

    pub fn clear_client(&mut self) {
        self.input_authority.client_changed();
        self.lifecycle.clear_client();
    }

    /// A change of manager or pane retires any pending selection, even
    /// when the adapter subsequently reinstalls the same handle.
    pub fn replace_mux_binding(&mut self) {
        self.input_authority.revoke();
        self.lifecycle.replace_mux_binding(false);
    }

    pub fn binding(&self) -> TerminalBinding {
        self.lifecycle.binding()
    }

    pub fn bound(&self, binding: &TerminalBinding) -> bool {
        self.lifecycle.bound(binding)
    }

    pub fn arm_startup_clear(&mut self) -> Option<StartupClear> {
        self.lifecycle.arm_startup_clear()
    }

    pub fn finish_startup_clear(&mut self, ticket: &StartupClear, ready: bool) -> Option<bool> {
        self.lifecycle.finish_startup_clear(ticket, ready)
    }

    pub fn cancel_startup_clear(&mut self) {
        self.lifecycle.cancel_startup_clear();
    }

    pub fn platform_output(
        &mut self,
        claim: &TerminalClientObservation,
        text: Vec<u16>,
    ) -> Option<Vec<u16>> {
        self.lifecycle.platform_output(claim, text)
    }

    pub fn take_client_exit_tail(&mut self, claim: &TerminalClientObservation) -> Option<Vec<u16>> {
        self.lifecycle.take_exit_tail(claim)
    }

    pub fn client_exit_current(&self, claim: &TerminalClientObservation) -> bool {
        self.lifecycle.client_exit_current(claim)
    }

    pub fn retire_interactive_observer(&mut self) {
        self.lifecycle.retire_interactive_observer();
    }

    pub fn client_output_current(&self, claim: &TerminalClientObservation) -> bool {
        self.lifecycle.client_output_current(claim)
    }

    pub fn begin_client_exit(&mut self, claim: &TerminalClientObservation) -> bool {
        self.lifecycle.begin_client_exit(claim)
    }

    pub fn finish_client_exit(
        &mut self,
        claim: &TerminalClientObservation,
        docker_continuation: bool,
        has_pane: bool,
        exit_code: i32,
        monotonic: f64,
    ) -> Option<ClientExit> {
        let kind = self.lifecycle.finish_client_exit(claim)?;
        self.input_authority.client_changed();
        let breaker_count = match kind {
            TerminalClientKind::Interactive => {
                self.record_interactive_exit(docker_continuation, has_pane, exit_code, monotonic)
            }
            TerminalClientKind::Shell => {
                self.cancel_launch_settle();
                self.live_status.client_exited(false);
                None
            }
            TerminalClientKind::Prompt => {
                self.live_status.set_client_pid(None);
                None
            }
        };
        Some(ClientExit {
            kind,
            breaker_count,
        })
    }

    pub fn lifecycle_in_flight(&self) -> bool {
        self.lifecycle.in_flight()
    }

    pub fn started_at(&self) -> f64 {
        self.lifecycle.started_at()
    }

    #[cfg(test)]
    fn begin_lifecycle(&mut self) -> Option<PaneOperation> {
        self.begin_session_lifecycle(&crate::live_sessions::SessionSubject::fixture())
    }

    pub fn begin_session_lifecycle(
        &mut self,
        subject: &crate::live_sessions::SessionSubject,
    ) -> Option<PaneOperation> {
        let operation = self.lifecycle.begin(subject)?;
        self.cancel_launch_settle();
        self.invalidate_observations();
        Some(operation)
    }

    pub fn finish_lifecycle(&mut self, operation: &PaneOperation, at: f64) -> bool {
        self.lifecycle.finish(operation, at)
    }

    pub fn lifecycle_current(&self, operation: &PaneOperation) -> bool {
        self.lifecycle.current(operation)
    }

    fn observation_epoch(&self) -> Option<u32> {
        self.live_observation_epoch()
            .filter(|_| !self.lifecycle_in_flight())
    }

    fn live_observation_epoch(&self) -> Option<u32> {
        if self.stopped() || self.closing() {
            None
        } else {
            self.epoch
        }
    }

    fn invalidate_observations(&mut self) {
        self.provider.invalidate();
        self.epoch = self.epoch.and_then(|epoch| epoch.checked_add(1));
    }

    /// Accept a single close attempt for each observed provider exit.
    pub fn take_clean_close(&mut self, confirming_reads: u32, already_closing: bool) -> bool {
        let Some(at) = self.exit.map(|exit| exit.at) else {
            return false;
        };
        let candidate = CleanExitCandidate {
            pane_exit: self.exit,
            confirming_reads,
            pane_lifecycle_in_flight: self.lifecycle_in_flight(),
            closing: already_closing || self.closing() || self.stopped(),
            pane_started_at: self.started_at(),
        };
        let attempt = if at == 0.0 { 0 } else { at.to_bits() };
        !self.transport_scope()
            && candidate.should_close()
            && self.attempted_clean_exits.insert(attempt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(placement: PanePlacement) -> SessionTerminal {
        SessionTerminal::new(placement, false, true, false)
    }

    #[test]
    fn an_unconfirmed_write_denies_original_and_replacement_input() {
        let mut pane = terminal(PanePlacement::Worker);
        let identity = InputIdentity {
            workspace_epoch: 1,
            mode: "claude".encode_utf16().collect(),
            owner: None,
            protocol: input::InputProtocol::default(),
            mux: None,
            pane: None,
            pty: Some(input::InputObject::default()),
            registered: false,
        };
        let original = pane.capture_input(Some(identity.clone()));
        assert!(pane.admits_input(&original, Some(identity.clone())));
        let verification = pane.reserve_submit_verification().unwrap();
        assert!(pane.arm_submit_verification(&verification));

        assert!(pane.hold_unconfirmed_input());
        assert!(!pane.hold_unconfirmed_input());
        assert!(!pane.admits_input(&original, Some(identity.clone())));
        assert!(!pane.finish_submit_verification(&verification));
        assert!(pane.reserve_submit_verification().is_none());
        assert!(pane.composer_wake_blocked(None, None, false, false));
        assert!(pane.begin_capacity_composer_write().is_none());

        pane.reset_pane(true);
        pane.viewer_attached();
        assert!(!pane.input_held());
        assert!(pane.unconfirmed_input_held());
        let replacement = InputIdentity {
            workspace_epoch: 2,
            ..identity
        };
        let next = pane.capture_input(Some(replacement.clone()));
        assert!(!pane.admits_input(&next, Some(replacement)));
    }

    fn exited(at: f64) -> PaneExit {
        PaneExit {
            status: Some(0.0),
            signal: None,
            at,
        }
    }

    #[test]
    fn only_the_current_stop_clears_the_published_console_state() {
        use live_status::Status;

        let mut pane = terminal(PanePlacement::Local);
        pane.live_status_mut().set_client_pid(Some(42.0));
        pane.live_status_mut().assign_task(vec![0xd800]);
        let request = StopRequest {
            client: StopClient::Console,
            target: StopTarget::Detach,
        };
        let foreign = terminal(PanePlacement::Local).begin_stop(request).unwrap();
        let stop = pane.begin_stop(request).unwrap();
        assert_eq!(pane.take_stop_client(&foreign), None);
        assert_eq!(pane.settle_stop_client(&stop), None);
        assert_eq!(pane.live_status().client_pid(), Some(42.0));
        assert_eq!(pane.live_status().task(), Some([0xd800].as_slice()));
        assert_eq!(pane.live_status().status(), Status::Busy);
        assert_eq!(
            pane.take_stop_client(&stop),
            Some(StopClientEffect::DetachConsole)
        );
        assert_eq!(pane.take_stop_client(&stop), None);
        assert_eq!(pane.settle_stop_client(&stop), Some(StopMuxEffect::Detach));
        assert_eq!(pane.settle_stop_client(&stop), None);
        assert_eq!(
            pane.settle_stop_mux(&stop, StopMuxObservation::NotIssued { registered: true }),
            Some(StopMuxOutcome::Confirmed)
        );
        assert!(pane.finish_stop(&stop));
        assert_eq!(pane.settle_stop_client(&stop), None);
        assert_eq!(pane.live_status().client_pid(), None);
        assert_eq!(pane.live_status().task(), None);
        assert_eq!(pane.live_status().status(), Status::Idle);
    }

    #[test]
    fn a_mux_stop_requires_the_current_client_step_and_cannot_settle_twice() {
        let mut pane = terminal(PanePlacement::Worker);
        let request = StopRequest {
            client: StopClient::Viewer,
            target: StopTarget::CandidatePane(StopClient::Viewer),
        };
        let stop = pane.begin_stop(request).unwrap();
        assert_eq!(
            pane.settle_stop_mux(
                &stop,
                StopMuxObservation::Acknowledged { registered: false }
            ),
            None
        );
        assert_eq!(
            pane.take_stop_client(&stop),
            Some(StopClientEffect::EndViewer)
        );
        assert_eq!(
            pane.settle_stop_client(&stop),
            Some(StopMuxEffect::EndCandidate)
        );
        assert_eq!(
            pane.settle_stop_mux(&stop, StopMuxObservation::Acknowledged { registered: true }),
            Some(StopMuxOutcome::CandidateRemains)
        );
        assert_eq!(
            pane.settle_stop_mux(
                &stop,
                StopMuxObservation::Acknowledged { registered: false }
            ),
            None
        );
        assert!(pane.finish_stop(&stop));
        let retry = pane.begin_stop(request).unwrap();
        assert_eq!(pane.take_stop_client(&stop), None);
        assert_eq!(
            pane.take_stop_client(&retry),
            Some(StopClientEffect::EndViewer)
        );
        assert_eq!(
            pane.settle_stop_client(&retry),
            Some(StopMuxEffect::EndCandidate)
        );
        assert_eq!(
            pane.settle_stop_mux(&retry, StopMuxObservation::Refused),
            Some(StopMuxOutcome::Unconfirmed)
        );
    }

    #[test]
    fn completed_lifecycle_and_failed_close_each_invalidate_an_inflight_read() {
        let mut pane = terminal(PanePlacement::Local);
        let mut before = pane.begin_pane_end_observation().unwrap();
        let first = pane.begin_lifecycle().unwrap();
        let second = pane.begin_lifecycle().unwrap();
        assert!(!pane.finish_lifecycle(&first, 300.0));
        assert_eq!(pane.started_at(), 0.0);
        assert!(!pane.finish_lifecycle(&first, 999.0));
        assert!(pane.begin_pane_end_observation().is_none());
        assert!(pane.finish_lifecycle(&second, 301.0));
        assert_eq!(
            pane.finish_pane_end_observation(
                &mut before,
                true,
                crate::terminal_pane::Liveness::Dead
            ),
            PaneEndResult::Changed
        );
        let mut before_close = pane.begin_pane_end_observation().unwrap();
        pane.mark_closing(true);
        pane.mark_closing(false);
        assert_eq!(
            pane.finish_pane_end_observation(
                &mut before_close,
                true,
                crate::terminal_pane::Liveness::Dead
            ),
            PaneEndResult::Changed
        );
        let mut fresh = pane.begin_pane_end_observation().unwrap();
        assert_eq!(
            pane.finish_pane_end_observation(
                &mut fresh,
                true,
                crate::terminal_pane::Liveness::Dead
            ),
            PaneEndResult::Ended
        );
    }

    #[test]
    fn worker_inspection_and_unavailable_reports_leave_input_held() {
        let mut pane = terminal(PanePlacement::Worker);
        pane.record_client_exit(false, true);
        assert_eq!(pane.health(), RuntimeHealth::Disconnected);
        pane.hold_viewer();
        pane.request_inspection();
        assert!(pane.inspection_requested());
        assert!(pane.record_exit(true, Some(exited(12_000.0))));
        assert!(!pane.record_exit(true, None));
        assert!(pane.input_held());
        assert!(!pane.take_clean_close(2, false));
        pane.reset_pane(false);
        assert!(!pane.inspection_requested());
        assert!(!pane.input_held());
        assert_eq!(pane.health(), RuntimeHealth::Unknown);
    }

    #[test]
    fn consumes_a_close_attempt_once_and_preserves_startup_and_transport_fences() {
        let mut pane = terminal(PanePlacement::Local);
        let start = pane.begin_lifecycle().unwrap();
        assert!(pane.finish_lifecycle(&start, 200.0));
        pane.record_exit(true, Some(exited(10_199.0)));
        assert!(!pane.take_clean_close(2, false));
        let exit = Some(exited(10_200.0));
        pane.record_exit(true, exit);
        assert!(!pane.take_clean_close(1, false));
        assert!(!pane.take_clean_close(2, true));
        assert!(pane.take_clean_close(2, false));
        pane.record_exit(true, None);
        pane.record_exit(true, exit);
        assert!(!pane.take_clean_close(2, false));
    }

    #[test]
    fn awaiting_operation_cannot_reopen_a_stopped_pane_or_finish_a_different_pane() {
        let mut pane = terminal(PanePlacement::Worker);
        let mut successor = terminal(PanePlacement::Worker);
        let mut observation = pane.begin_pane_end_observation().unwrap();
        let start = pane.begin_lifecycle().unwrap();
        let other = successor.begin_lifecycle().unwrap();
        assert!(!successor.finish_lifecycle(&start, 10.0));
        assert!(successor.lifecycle_in_flight());
        pane.mark_closing(true);
        assert!(pane.begin_lifecycle().is_none());
        let request = StopRequest {
            client: StopClient::Absent,
            target: StopTarget::Direct,
        };
        let stop = pane.begin_stop(request).unwrap();
        assert!(pane.stop_current(&stop));
        assert!(pane.begin_stop(request).is_none());
        assert!(!successor.finish_stop(&stop));
        pane.mark_closing(false);
        assert!(pane.stopped());
        assert!(!pane.finish_lifecycle(&start, 20.0));
        assert_eq!(pane.started_at(), 0.0);
        assert!(!pane.lifecycle_in_flight());
        assert!(pane.begin_lifecycle().is_none());
        assert_eq!(
            pane.finish_pane_end_observation(
                &mut observation,
                true,
                crate::terminal_pane::Liveness::Dead
            ),
            PaneEndResult::Changed
        );
        assert!(!pane.admits_provider_input(true, None));
        pane.record_client_exit(false, true);
        assert!(!pane.client_lost());
        assert!(pane.finish_stop(&stop));
        assert!(successor.finish_lifecycle(&other, 30.0));
    }
}
