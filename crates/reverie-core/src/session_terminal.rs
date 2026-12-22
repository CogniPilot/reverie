//! Lifecycle policy of one Office session's pane and disposable viewer.
use std::collections::HashSet;

use crate::terminal_control::LiveTerminalFilter;
use crate::terminal_input_receipts::InputSubject;
use crate::terminal_input_receipts::watermarks::InputWatermarks;
use crate::terminal_pane::{CleanExitCandidate, PaneExit, can_observe_exit};
pub mod context;
pub mod conversation;
pub mod input;
pub mod provider;
pub mod sizing;
use input::{InputAuthority, InputIdentity};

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

pub struct SessionTerminal {
    placement: PanePlacement,
    discovered: bool,
    exit: Option<PaneExit>,
    attempted_clean_exits: HashSet<u64>,
    input: ViewerInput,
    client_lost: bool,
    closing: bool,
    lifecycle_ops: usize,
    started_at: f64,
    epoch: Option<u32>,
    input_watermarks: InputWatermarks,
    input_authority: InputAuthority,
    provider: provider::Recovery,
    output: LiveTerminalFilter,
    sizing: sizing::TerminalSizing,
    context: context::ContextReset,
    compaction: Option<context::Compaction>,
    submission: context::Submission,
}

impl SessionTerminal {
    pub fn new(
        placement: PanePlacement,
        discovered: bool,
        docker_continuation: bool,
        restored_hold: bool,
    ) -> Self {
        Self {
            placement,
            discovered,
            exit: None,
            attempted_clean_exits: HashSet::new(),
            input: ViewerInput::from_hold(
                restored_hold && placement.has_repairable_viewer(docker_continuation),
            ),
            client_lost: false,
            closing: false,
            lifecycle_ops: 0,
            started_at: 0.0,
            epoch: Some(0),
            input_watermarks: InputWatermarks::default(),
            input_authority: InputAuthority::default(),
            provider: provider::Recovery::default(),
            output: LiveTerminalFilter::default(),
            sizing: sizing::TerminalSizing::default(),
            context: context::ContextReset::default(),
            compaction: None,
            submission: context::Submission::default(),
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

    pub fn admits_input(
        &mut self,
        original: &InputSubject,
        identity: Option<InputIdentity>,
    ) -> bool {
        self.input_authority.current(original, identity) && !self.input_held() && !self.closing()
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

    pub fn inspection_requested(&self) -> bool {
        self.input == ViewerInput::InspectionRequested
    }

    pub fn client_lost(&self) -> bool {
        self.client_lost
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

    pub fn record_client_exit(&mut self, docker_continuation: bool, has_pane: bool, stopped: bool) {
        if !stopped && has_pane && self.placement.has_repairable_viewer(docker_continuation) {
            self.client_lost = true;
        }
    }

    pub fn reset_pane(&mut self, hold_input: bool) {
        self.exit = None;
        self.input = ViewerInput::from_hold(hold_input);
        self.client_lost = false;
        self.invalidate_observations();
    }

    pub fn closing(&self) -> bool {
        self.closing
    }

    pub fn mark_closing(&mut self, closing: bool) {
        if self.closing != closing {
            self.closing = closing;
            self.invalidate_observations();
        }
    }

    pub fn lifecycle_in_flight(&self) -> bool {
        self.lifecycle_ops > 0
    }

    pub fn started_at(&self) -> f64 {
        self.started_at
    }

    pub fn begin_lifecycle(&mut self) {
        self.lifecycle_ops += 1;
        self.invalidate_observations();
    }

    pub fn finish_lifecycle(&mut self, at: f64) {
        if let Some(remaining) = self.lifecycle_ops.checked_sub(1) {
            self.lifecycle_ops = remaining;
            self.started_at = at;
        }
    }

    pub fn observation(&self) -> Option<u32> {
        if self.closing() || self.lifecycle_in_flight() {
            None
        } else {
            self.epoch
        }
    }

    pub fn confirms_ended(&self, observation: u32, dead: bool) -> bool {
        dead && self.observation() == Some(observation)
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
            closing: already_closing || self.closing,
            pane_started_at: self.started_at,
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

    fn exited(at: f64) -> PaneExit {
        PaneExit {
            status: Some(0.0),
            signal: None,
            at,
        }
    }

    #[test]
    fn completed_lifecycle_and_failed_close_each_invalidate_an_inflight_read() {
        let mut pane = terminal(PanePlacement::Local);
        let before = pane.observation().unwrap();
        pane.begin_lifecycle();
        pane.begin_lifecycle();
        pane.finish_lifecycle(300.0);
        assert!(pane.observation().is_none());
        pane.finish_lifecycle(301.0);
        assert!(!pane.confirms_ended(before, true));
        let before_close = pane.observation().unwrap();
        pane.mark_closing(true);
        pane.mark_closing(false);
        assert!(!pane.confirms_ended(before_close, true));
        assert!(pane.confirms_ended(pane.observation().unwrap(), true));
    }

    #[test]
    fn worker_inspection_and_unavailable_reports_leave_input_held() {
        let mut pane = terminal(PanePlacement::Worker);
        pane.record_client_exit(false, true, false);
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
        pane.begin_lifecycle();
        pane.finish_lifecycle(200.0);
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
}
