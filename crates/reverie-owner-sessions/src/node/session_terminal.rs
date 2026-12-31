//! Node transport for the live session's native terminal state.
use super::{
    console_pty::{DirectExit, OfficeConsolePty},
    input_identity::OfficeInputIdentity,
    input_receipts::OfficeInputSubject,
    provider_hooks::OfficeHookAuthority,
    session_identity::OfficeSessionSource,
    session_runtime::OfficeSessionRuntime,
    terminal_panes::OfficePaneExit,
};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::attachments::SessionAttachments;
use reverie_core::live_sessions::SessionSubject;
use reverie_core::session_terminal::{
    LaunchSettle, MuxWrite, PaneOperation, PanePlacement, PaneRouting, RuntimeHealth,
    SessionTerminal, StartupClear, TerminalClientKind, TerminalClientObservation,
    context::{CompactionReport, ResetCause},
    sizing::{Dimensions, Viewport},
};
use reverie_core::terminal_control::{ControlPolicy, LiveTerminalOutput};
use reverie_core::terminal_input_receipts::watermarks::InputSequence;
use tokio::sync::watch;

mod attachments;
mod automation;
mod boxed_viewer;
mod candidate;
mod compaction_expiry;
mod composer_custody;
mod launch_settle;
mod live_status;
mod mux_restart;
mod mux_startup;
mod office_composer;
mod pane_reads;
mod persistence;
mod provider_checks;
mod startup;
mod startup_screen;
mod stop;
mod submit_verification;
mod viewer_probe;
pub use attachments::{office_external_attachment_id, office_public_attachment_row};
pub use boxed_viewer::{OfficeBoxedViewerAction, OfficeBoxedViewerProof};
pub use candidate::{
    OfficeCandidateClient, OfficeCandidateObservation, OfficeCandidatePane, OfficeCandidateStop,
    office_select_candidate_stop,
};
pub use compaction_expiry::OfficeCompactionExpiry;
pub use composer_custody::{OfficeCapacityComposerWrite, OfficeComposerHold};
pub use launch_settle::{OfficeLaunchOutcome, OfficeLaunchSettle};
pub use live_status::OfficeSessionStatus;
pub use mux_restart::{
    OfficeMuxRestart, OfficeMuxRestartDriver, OfficeMuxRestartTurn, OfficeRestartCommand,
    OfficeRestartObservation,
};
pub use mux_startup::{
    OfficeMuxFallbackEvidence, OfficeMuxStartup, OfficeMuxStartupAdmission,
    OfficeMuxStartupAttachment, OfficeMuxStartupClient, OfficeMuxStartupDelivery,
};
pub use office_composer::OfficeSweepVisit;
pub use pane_reads::{
    OfficePaneEndObservation, OfficePaneEndResult, OfficePaneInspection,
    OfficePaneInspectionResult, OfficePaneScreenJoin, OfficePaneScreenRead, OfficePaneScreenStart,
};
pub use persistence::{OfficeSessionPersistence, OfficeSessionSnapshotKind};
pub use provider_checks::{OfficeProviderEffect, OfficeProviderRead};
pub use startup::{
    OfficeDirectPtyVacancy, OfficeSessionStartKind, OfficeSessionStartObservation,
    OfficeSessionStartRefusal,
};
pub use stop::{
    OfficeMuxEndReply, OfficeSessionStop, OfficeStopClient, OfficeStopClientEffect,
    OfficeStopMuxEffect,
};
pub use submit_verification::OfficeSubmitVerification;
pub use viewer_probe::{
    OfficeViewerProbe, OfficeViewerProbeConfig, OfficeViewerProbeRetry, OfficeViewerReconnect,
};

#[napi(object)]
pub struct OfficeSessionPlacement {
    pub use_mux: bool,
    pub docker: bool,
    pub remote: bool,
    pub worker_socket: Option<String>,
    pub resource_launch: bool,
    pub remote_viewer: bool,
    pub discovered: bool,
    pub docker_continuation: bool,
    pub restored_hold: bool,
    pub restored_unconfirmed_input: Option<bool>,
}

#[napi]
pub struct OfficeSessionTerminal {
    pub(super) subject: SessionSubject,
    pub(super) terminal: SessionTerminal,
    direct_exit: Option<DirectExit>,
    pty_size: Dimensions,
    launch_timer: Option<watch::Sender<()>>,
    compaction_timer: Option<watch::Sender<()>>,
    office_sweep_timer: Option<watch::Sender<()>>,
    retain_permission_recipe: bool,
    attachments: SessionAttachments,
    screen_replies: pane_reads::ScreenReplies,
    provider_reply: Option<provider_checks::PendingProviderCheck>,
    first_run: super::first_run_scan::OfficeFirstRunScan,
    maintenance: super::token_maintenance::OfficeTokenMaintenance,
    resume: super::limit_resume::OfficeLimitResume,
}

#[napi]
pub struct OfficePaneOperation {
    operation: PaneOperation,
}

#[napi]
pub struct OfficeTerminalClientObservation(TerminalClientObservation);

#[napi(object, object_from_js = false)]
pub struct OfficeTerminalClientDrain {
    pub tail: Utf16String,
}

#[napi]
pub struct OfficeStartupClear(StartupClear);

#[napi(string_enum = "kebab-case")]
pub enum OfficeTerminalClientKind {
    Interactive,
    Shell,
    Prompt,
}

impl From<OfficeTerminalClientKind> for TerminalClientKind {
    fn from(kind: OfficeTerminalClientKind) -> Self {
        match kind {
            OfficeTerminalClientKind::Interactive => Self::Interactive,
            OfficeTerminalClientKind::Shell => Self::Shell,
            OfficeTerminalClientKind::Prompt => Self::Prompt,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeTerminalClientExit {
    pub breaker_count: Option<u32>,
}

#[napi]
pub struct OfficeMuxWrite(MuxWrite);

#[napi(object)]
pub struct OfficeSessionContextReset {
    pub count: f64,
    pub at: f64,
    pub cause: String,
    pub conversation_at: f64,
}

#[napi(object)]
pub struct OfficeTerminalSize {
    pub cols: u32,
    pub rows: u32,
}

impl From<OfficeTerminalSize> for Dimensions {
    fn from(size: OfficeTerminalSize) -> Self {
        Self {
            cols: size.cols,
            rows: size.rows,
        }
    }
}

impl From<Dimensions> for OfficeTerminalSize {
    fn from(size: Dimensions) -> Self {
        Self {
            cols: size.cols,
            rows: size.rows,
        }
    }
}

#[napi(object)]
pub struct OfficeResizeObservation {
    pub requested: OfficeTerminalSize,
    pub attached: bool,
    pub viewport: Option<String>,
    pub force: bool,
    pub now: f64,
}

#[napi(object)]
pub struct OfficeLiveOutput {
    pub text: Option<Utf16String>,
    pub deferred: bool,
    pub mouse_tracking_changes: Vec<bool>,
}

impl From<LiveTerminalOutput> for OfficeLiveOutput {
    fn from(output: LiveTerminalOutput) -> Self {
        match output {
            LiveTerminalOutput::Filtered {
                text,
                mouse_tracking_changes,
            } => Self {
                text: Some(text.into()),
                deferred: false,
                mouse_tracking_changes,
            },
            output => Self {
                text: None,
                deferred: output == LiveTerminalOutput::Deferred,
                mouse_tracking_changes: Vec::new(),
            },
        }
    }
}

#[napi]
pub fn office_terminal_control_policy(alternate_screen: Option<String>, uses_mux: bool) -> String {
    ControlPolicy::for_cli(alternate_screen.as_deref(), uses_mux)
        .name()
        .into()
}

#[napi(object, object_from_js = false)]
pub struct OfficeSessionControls {
    pub terminal: OfficeSessionTerminal,
    pub hooks: OfficeHookAuthority,
}

/// Bind the source and runtime once. Later callbacks cannot substitute another
/// assignment or supply a reconstructed mode in place of the original selection.
#[napi]
pub fn office_create_session_controls(
    config: OfficeSessionPlacement,
    source: &OfficeSessionSource,
    runtime: &OfficeSessionRuntime,
) -> OfficeSessionControls {
    let placement = PanePlacement::select(
        config.docker,
        config.remote,
        config
            .worker_socket
            .as_ref()
            .is_some_and(|socket| !socket.is_empty()),
    );
    let mut terminal = SessionTerminal::with_routing(
        placement,
        config.discovered,
        config.docker_continuation,
        config.restored_hold,
        if config.use_mux {
            PaneRouting::Mux
        } else {
            PaneRouting::Direct
        },
    );
    if config.restored_unconfirmed_input == Some(true) {
        terminal.hold_unconfirmed_input();
    }
    let (subject, authority) =
        SessionSubject::with_provider(source.shared(), runtime.shared(), &terminal);
    let hooks = OfficeHookAuthority {
        authority,
        placement: reverie_core::provider_launch::LaunchPlacement::new(
            placement,
            config.worker_socket,
            source.shared().origin().worker_attach_only || config.remote_viewer,
            config.resource_launch,
            config.docker_continuation,
        ),
    };
    let terminal = OfficeSessionTerminal {
        subject,
        terminal,
        direct_exit: None,
        pty_size: Dimensions {
            cols: 120,
            rows: 40,
        },
        launch_timer: None,
        compaction_timer: None,
        office_sweep_timer: None,
        retain_permission_recipe: false,
        attachments: SessionAttachments::default(),
        screen_replies: pane_reads::ScreenReplies::default(),
        provider_reply: None,
        first_run: super::first_run_scan::OfficeFirstRunScan::new(None),
        maintenance: super::token_maintenance::OfficeTokenMaintenance::new(None, None),
        resume: super::limit_resume::OfficeLimitResume::new(),
    };
    OfficeSessionControls { terminal, hooks }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi(getter)]
    pub fn uses_mux(&self) -> bool {
        self.terminal.uses_mux()
    }

    #[napi]
    pub fn bind_boxed_viewer(&mut self, hooks: &OfficeHookAuthority) -> bool {
        hooks
            .placement
            .bind_boxed_viewer(&hooks.authority, &mut self.terminal)
    }

    #[napi]
    pub fn stage_client(&mut self) {
        self.direct_exit = None;
        self.terminal.stage_client();
    }

    #[napi]
    pub fn bind_client(
        &mut self,
        kind: OfficeTerminalClientKind,
    ) -> OfficeTerminalClientObservation {
        self.direct_exit = None;
        OfficeTerminalClientObservation(self.terminal.bind_client(kind.into()))
    }

    #[napi]
    pub fn bind_direct_client(
        &mut self,
        kind: OfficeTerminalClientKind,
        original: Option<&OfficeConsolePty>,
    ) -> OfficeTerminalClientObservation {
        let observation = self.bind_client(kind);
        self.direct_exit = original.and_then(OfficeConsolePty::direct_exit);
        observation
    }

    #[napi]
    pub fn clear_client(&mut self) {
        self.direct_exit = None;
        self.terminal.clear_client();
    }

    #[napi]
    pub fn arm_startup_clear(&mut self) -> Option<OfficeStartupClear> {
        self.terminal.arm_startup_clear().map(OfficeStartupClear)
    }

    #[napi]
    pub fn finish_startup_clear(
        &mut self,
        ticket: &OfficeStartupClear,
        ready: bool,
    ) -> Option<bool> {
        self.terminal.finish_startup_clear(&ticket.0, ready)
    }

    #[napi]
    pub fn cancel_startup_clear(&mut self) {
        self.terminal.cancel_startup_clear();
    }

    #[napi]
    pub fn client_output_current(&self, claim: &OfficeTerminalClientObservation) -> bool {
        self.terminal.client_output_current(&claim.0)
    }

    #[napi]
    pub fn platform_output(
        &mut self,
        claim: &OfficeTerminalClientObservation,
        text: Utf16String,
    ) -> Option<Utf16String> {
        self.terminal
            .platform_output(&claim.0, text.to_vec())
            .map(Into::into)
    }

    #[napi]
    pub fn begin_client_exit(
        &mut self,
        claim: &OfficeTerminalClientObservation,
    ) -> Option<OfficeTerminalClientDrain> {
        self.terminal
            .take_client_exit_tail(&claim.0)
            .map(|tail| OfficeTerminalClientDrain { tail: tail.into() })
    }

    #[napi]
    pub fn client_exit_current(&self, claim: &OfficeTerminalClientObservation) -> bool {
        self.terminal.client_exit_current(&claim.0)
    }

    #[napi]
    pub fn finish_client_exit(
        &mut self,
        claim: &OfficeTerminalClientObservation,
        docker_continuation: bool,
        has_pane: bool,
        exit_code: i32,
        monotonic: f64,
    ) -> Option<OfficeTerminalClientExit> {
        let exit = self.terminal.finish_client_exit(
            &claim.0,
            docker_continuation,
            has_pane,
            exit_code,
            monotonic,
        )?;
        if exit.kind != TerminalClientKind::Prompt {
            self.launch_timer = None;
        }
        Some(OfficeTerminalClientExit {
            breaker_count: exit.breaker_count,
        })
    }

    #[napi(getter)]
    pub fn context_reset(&self) -> OfficeSessionContextReset {
        let reset = self.terminal.context_reset();
        OfficeSessionContextReset {
            count: reset.count as f64,
            at: reset.at,
            cause: reset.cause.map_or("none", ResetCause::label).into(),
            conversation_at: reset.conversation_at,
        }
    }

    #[napi]
    pub fn note_context_reset(&mut self, cause: String, now: f64) -> napi::Result<()> {
        let cause = ResetCause::parse(&cause)
            .ok_or_else(|| napi::Error::from_reason("Invalid context reset"))?;
        self.terminal.note_context_reset(cause, now);
        Ok(())
    }

    #[napi(getter)]
    pub fn compacting_since(&self) -> Option<f64> {
        self.terminal.compacting_since()
    }

    #[napi]
    pub fn note_compaction(
        &mut self,
        report: String,
        now: f64,
        monotonic: f64,
    ) -> napi::Result<bool> {
        let report = CompactionReport::parse(&report)
            .ok_or_else(|| napi::Error::from_reason("Invalid compaction report"))?;
        let changed = self.terminal.note_compaction(report, now, monotonic);
        if self.terminal.compacting_since().is_none() {
            self.compaction_timer = None;
        }
        Ok(changed)
    }

    #[napi]
    pub fn arm_compaction_expiry(&mut self, monotonic: f64) -> Option<OfficeCompactionExpiry> {
        if self.compaction_timer.is_some() {
            return None;
        }
        let (attempt, delay) = self.terminal.compaction_expiry(monotonic)?;
        let (timer, expiry) = OfficeCompactionExpiry::new(attempt, delay);
        self.compaction_timer = Some(timer);
        Some(expiry)
    }

    #[napi]
    pub fn expire_compaction(&mut self, expiry: &OfficeCompactionExpiry, monotonic: f64) -> bool {
        let expired = self.terminal.expire_compaction(&expiry.attempt, monotonic);
        if expired {
            self.compaction_timer = None;
        }
        expired
    }

    #[napi(getter)]
    pub fn last_submit_at(&self) -> f64 {
        self.terminal.last_submit_at()
    }

    #[napi]
    pub fn restore_submission(&mut self, at: f64) {
        self.terminal.restore_submission(at);
    }

    #[napi]
    pub fn record_submission(&mut self, at: f64, monotonic: f64) {
        self.terminal.record_submission(at, monotonic);
    }

    #[napi]
    pub fn submission_settling(&self, monotonic: f64) -> bool {
        self.terminal.submission_settling(monotonic)
    }

    #[napi]
    pub fn arm_launch_settle(
        &mut self,
        restored: bool,
        external: bool,
        detects_work: bool,
        now: f64,
        monotonic: f64,
    ) -> Option<OfficeLaunchSettle> {
        self.launch_timer = None;
        let attempt =
            self.terminal
                .arm_launch_settle(restored, external, detects_work, now, monotonic)?;
        Some(self.schedule_launch_settle(attempt))
    }

    #[napi]
    pub fn arm_shell_settle(&mut self, monotonic: f64) -> Option<OfficeLaunchSettle> {
        self.launch_timer = None;
        let attempt = self.terminal.arm_shell_settle(monotonic)?;
        Some(self.schedule_launch_settle(attempt))
    }

    fn schedule_launch_settle(&mut self, attempt: LaunchSettle) -> OfficeLaunchSettle {
        let (timer, settle) = OfficeLaunchSettle::new(attempt);
        self.launch_timer = Some(timer);
        settle
    }

    #[napi]
    pub fn cancel_launch_settle(&mut self) {
        self.terminal.cancel_launch_settle();
        self.launch_timer = None;
    }

    #[napi]
    pub fn finish_launch_settle(
        &mut self,
        settle: &OfficeLaunchSettle,
        busy: bool,
        working: bool,
        detects_work: bool,
        monotonic: f64,
    ) -> Option<OfficeLaunchOutcome> {
        let outcome = self.terminal.finish_launch_settle(
            &settle.attempt,
            busy,
            working,
            detects_work,
            monotonic,
        )?;
        self.launch_timer = None;
        Some(outcome.into())
    }

    #[napi]
    pub fn desktop_sizing_connected(&mut self, connection: String, now: f64) {
        if let Ok(id) = connection.parse() {
            self.terminal.sizing_mut().desktop_connected(id, now);
        }
    }

    #[napi]
    pub fn desktop_sizing_disconnected(&mut self, connection: String) {
        if let Ok(id) = connection.parse() {
            self.terminal.sizing_mut().desktop_disconnected(id);
        }
    }

    #[napi]
    pub fn clear_desktop_sizing_claims(&mut self) {
        self.terminal.sizing_mut().clear_desktop_connections();
    }

    #[napi]
    pub fn desktop_sizing_activity(&mut self, now: f64) -> Option<OfficeTerminalSize> {
        self.terminal
            .sizing_mut()
            .desktop_activity(now)
            .map(Into::into)
    }

    #[napi(getter)]
    pub fn pty_size(&self) -> OfficeTerminalSize {
        self.pty_size.into()
    }

    #[napi]
    pub fn record_pty_size(&mut self, cols: u32, rows: u32) {
        self.pty_size = Dimensions { cols, rows };
    }

    #[cfg(target_os = "linux")]
    #[napi]
    pub fn resize_console_pty(
        &mut self,
        master: u32,
        pid: u32,
        cols: u16,
        rows: u16,
    ) -> napi::Result<()> {
        use reverie_core::worker_launch::TerminalSize;
        let requested = TerminalSize::try_new(cols, rows)
            .map_err(|_| napi::Error::from_reason("Invalid terminal dimensions"))?;
        let actual = reverie_host::terminal_pty::resize_console_client(master, pid, requested)
            .map_err(|_| {
                napi::Error::from_reason("The attached terminal resize could not be confirmed")
            })?;
        self.record_pty_size(u32::from(actual.cols()), u32::from(actual.rows()));
        Ok(())
    }

    #[napi]
    pub fn should_resize(&mut self, observation: OfficeResizeObservation) -> bool {
        let viewport = match observation.viewport.as_deref() {
            Some("desktop") => Viewport::Desktop,
            Some("mobile" | "tablet") => Viewport::Small,
            _ => Viewport::Unspecified,
        };
        self.terminal
            .sizing_mut()
            .target(
                observation.requested.into(),
                observation.attached.then_some(self.pty_size),
                viewport,
                observation.force,
                observation.now,
            )
            .is_some()
    }

    #[napi]
    pub fn capture_input(
        &mut self,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> OfficeInputSubject {
        OfficeInputSubject {
            subject: self
                .terminal
                .capture_input(identity.and_then(OfficeInputIdentity::into_identity)),
        }
    }

    #[napi]
    pub fn begin_mux_write(&mut self) -> OfficeMuxWrite {
        OfficeMuxWrite(self.terminal.begin_mux_write())
    }

    #[napi]
    pub fn finish_mux_write(&mut self, write: &OfficeMuxWrite) {
        self.terminal.finish_mux_write(&write.0);
    }

    #[napi(getter)]
    pub fn mux_writing(&self) -> bool {
        self.terminal.mux_writing()
    }

    #[napi]
    pub fn has_other_mux_writes(
        &self,
        original: Option<&OfficeMuxWrite>,
        enter: Option<&OfficeMuxWrite>,
    ) -> bool {
        self.terminal
            .has_other_mux_writes(original.map(|write| &write.0), enter.map(|write| &write.0))
    }

    #[napi]
    pub fn admits_input(
        &mut self,
        original: &OfficeInputSubject,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> bool {
        self.terminal.admits_input(
            &original.subject,
            identity.and_then(OfficeInputIdentity::into_identity),
        )
    }

    #[napi]
    pub fn filter_output(
        &mut self,
        text: Utf16String,
        alternate_screen: Option<String>,
    ) -> OfficeLiveOutput {
        let uses_mux = self.terminal.uses_mux();
        self.terminal
            .output_filter_mut()
            .feed(
                &text,
                ControlPolicy::for_cli(alternate_screen.as_deref(), uses_mux),
            )
            .into()
    }

    #[napi(getter)]
    pub fn mouse_tracking(&self) -> bool {
        self.terminal.output_filter().mouse_tracking()
    }

    #[napi]
    pub fn reset_output_filter(&mut self) -> bool {
        self.terminal.output_filter_mut().reset()
    }

    #[napi(getter)]
    pub fn worker_backed(&self) -> bool {
        self.terminal.worker_backed()
    }

    #[napi(getter)]
    pub fn health_scope(&self) -> String {
        if self.terminal.transport_scope() {
            "terminal"
        } else {
            "provider"
        }
        .to_owned()
    }

    #[napi(getter)]
    pub fn health(&self) -> String {
        match self.terminal.health() {
            RuntimeHealth::Unknown => "unknown",
            RuntimeHealth::Dead => "dead",
            RuntimeHealth::Disconnected => "disconnected",
        }
        .to_owned()
    }

    #[napi(getter)]
    pub fn pane_exit(&self) -> Option<OfficePaneExit> {
        self.terminal.exit().map(Into::into)
    }

    #[napi]
    pub fn can_observe_exit(&self, has_pane: bool) -> bool {
        self.terminal.can_observe_exit(has_pane)
    }

    #[napi]
    pub fn record_exit(&mut self, has_pane: bool, next: Option<OfficePaneExit>) -> bool {
        self.terminal.record_exit(has_pane, next.map(Into::into))
    }

    #[napi(getter)]
    pub fn input_held(&self) -> bool {
        self.terminal.input_held()
    }

    #[napi(getter)]
    pub fn unconfirmed_input_held(&self) -> bool {
        self.terminal.unconfirmed_input_held()
    }

    #[napi]
    pub fn hold_unconfirmed_input(&mut self) -> bool {
        self.terminal.hold_unconfirmed_input()
    }

    #[napi]
    pub fn last_input_seq(&self, client: Utf16String) -> f64 {
        self.terminal.input_watermarks().last(&client) as f64
    }

    #[napi]
    pub fn input_seq_spent(&self, client: Utf16String, seq: f64) -> bool {
        InputSequence::from_wire(seq)
            .is_none_or(|seq| self.terminal.input_watermarks().spent(&client, seq))
    }

    #[napi]
    pub fn claim_input_seq(&mut self, client: Utf16String, seq: f64) -> bool {
        InputSequence::from_wire(seq)
            .is_some_and(|seq| self.terminal.input_watermarks_mut().claim(&client, seq))
    }

    #[napi]
    pub fn forget_input_seq(&mut self, client: Utf16String, seq: f64) {
        if let Some(seq) = InputSequence::from_wire(seq) {
            self.terminal.input_watermarks_mut().forget(&client, seq);
        }
    }

    #[napi(getter)]
    pub fn inspection_requested(&self) -> bool {
        self.terminal.inspection_requested()
    }

    #[napi(getter)]
    pub fn client_lost(&self) -> bool {
        self.terminal.client_lost()
    }

    #[napi]
    pub fn hold_viewer(&mut self) {
        self.terminal.hold_viewer();
    }

    #[napi]
    pub fn request_inspection(&mut self) {
        self.terminal.request_inspection();
    }

    #[napi]
    pub fn viewer_attached(&mut self) {
        self.terminal.viewer_attached();
    }

    #[napi(getter)]
    pub fn respawn_blocked(&self) -> bool {
        self.terminal.respawn_blocked()
    }

    #[napi]
    pub fn reset_respawn_breaker(&mut self) {
        self.terminal.reset_respawn_breaker();
    }

    #[napi]
    pub fn reset_pane(&mut self, hold_input: bool) {
        self.terminal.reset_pane(hold_input);
        self.launch_timer = None;
    }

    #[napi(getter)]
    pub fn closing(&self) -> bool {
        self.terminal.closing()
    }

    #[napi]
    pub fn mark_closing(&mut self, closing: bool) {
        if self.terminal.closing() != closing {
            self.launch_timer = None;
        }
        self.terminal.mark_closing(closing);
    }

    #[napi(getter)]
    pub fn stopped(&self) -> bool {
        self.terminal.stopped()
    }

    #[napi]
    pub fn mark_stopped(&mut self) {
        self.terminal.mark_stopped();
        self.launch_timer = None;
        self.compaction_timer = None;
    }

    #[napi(getter)]
    pub fn lifecycle_in_flight(&self) -> bool {
        self.terminal.lifecycle_in_flight()
    }

    #[napi(getter)]
    pub fn started_at(&self) -> f64 {
        self.terminal.started_at()
    }

    #[napi]
    pub fn begin_lifecycle(&mut self) -> Option<OfficePaneOperation> {
        let operation = self.terminal.begin_session_lifecycle(&self.subject)?;
        self.launch_timer = None;
        Some(OfficePaneOperation { operation })
    }

    #[napi]
    pub fn finish_lifecycle(&mut self, operation: &OfficePaneOperation, at: f64) -> bool {
        self.terminal.finish_lifecycle(&operation.operation, at)
    }

    #[napi]
    pub fn lifecycle_current(&self, operation: &OfficePaneOperation) -> bool {
        self.terminal.lifecycle_current(&operation.operation)
    }

    #[napi]
    pub fn take_clean_close(&mut self, confirming_reads: u32, closing: bool) -> bool {
        self.terminal.take_clean_close(confirming_reads, closing)
    }
}
