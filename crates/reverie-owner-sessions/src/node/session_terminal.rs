//! Node transport for the live session's native terminal state.
use super::{
    input_identity::OfficeInputIdentity,
    input_receipts::OfficeInputSubject,
    provider_recovery::{self, OfficeProviderCheck, OfficeProviderDecision, OfficeProviderReading},
    terminal_panes::OfficePaneExit,
};
use napi::bindgen_prelude::{Either, Utf16String};
use napi_derive::napi;
use reverie_core::session_terminal::{
    PanePlacement, RuntimeHealth, SessionTerminal,
    context::{CompactionReport, ResetCause},
    sizing::{Dimensions, Viewport},
};
use reverie_core::terminal_control::{ControlPolicy, LiveTerminalOutput};
use reverie_core::terminal_input_receipts::watermarks::InputSequence;

#[napi(object)]
pub struct OfficeSessionPlacement {
    pub docker: bool,
    pub remote: bool,
    pub worker_socket: bool,
    pub discovered: bool,
    pub docker_continuation: bool,
    pub restored_hold: bool,
}

#[napi]
pub struct OfficeSessionTerminal {
    terminal: SessionTerminal,
    pty_size: Dimensions,
}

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

#[napi]
impl OfficeSessionTerminal {
    #[napi(constructor)]
    pub fn new(config: OfficeSessionPlacement) -> Self {
        let placement = PanePlacement::select(config.docker, config.remote, config.worker_socket);
        Self {
            terminal: SessionTerminal::new(
                placement,
                config.discovered,
                config.docker_continuation,
                config.restored_hold,
            ),
            pty_size: Dimensions {
                cols: 120,
                rows: 40,
            },
        }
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
        Ok(self.terminal.note_compaction(report, now, monotonic))
    }

    #[napi]
    pub fn compaction_remaining(&self, monotonic: f64) -> Option<f64> {
        self.terminal.compaction_remaining(monotonic)
    }

    #[napi]
    pub fn expire_compaction(&mut self, monotonic: f64) -> bool {
        self.terminal.expire_compaction(monotonic)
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
    pub fn replace_provider_hold(&mut self, kind: Option<String>) -> napi::Result<()> {
        self.terminal
            .replace_provider_hold(provider_recovery::hold_kind(kind.as_deref())?);
        Ok(())
    }

    #[napi(getter)]
    pub fn provider_hold_kind(&self) -> Option<String> {
        self.terminal
            .provider_hold_kind()
            .map(provider_recovery::hold_label)
    }

    #[napi(getter)]
    pub fn has_provider_presence(&self) -> bool {
        self.terminal.has_provider_presence()
    }

    #[napi]
    pub fn provider_presence(
        &mut self,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> Option<String> {
        self.terminal
            .provider_presence(identity.and_then(OfficeInputIdentity::into_identity))
            .map(|presence| provider_recovery::presence_source(presence).into())
    }

    #[napi]
    pub fn admits_provider_input(
        &mut self,
        engine_view: bool,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> bool {
        self.terminal.admits_provider_input(
            engine_view,
            identity.and_then(OfficeInputIdentity::into_identity),
        )
    }

    #[napi(getter)]
    pub fn last_provider_check(&self) -> Option<OfficeProviderDecision> {
        self.terminal.last_provider_check().map(Into::into)
    }

    #[napi]
    pub fn begin_provider_check(
        &mut self,
        observation: String,
        engine_view: bool,
        stopped: bool,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> napi::Result<Either<OfficeProviderDecision, OfficeProviderCheck>> {
        Ok(provider_recovery::step(self.terminal.begin_provider_check(
            provider_recovery::claim(&observation)?,
            engine_view,
            stopped,
            identity.and_then(OfficeInputIdentity::into_identity),
        )))
    }

    #[napi]
    pub fn finish_provider_check(
        &mut self,
        check: &OfficeProviderCheck,
        identity: Option<OfficeInputIdentity<'_>>,
        reading: Option<OfficeProviderReading>,
    ) -> OfficeProviderDecision {
        self.terminal
            .finish_provider_check(
                &check.check,
                identity.and_then(OfficeInputIdentity::into_identity),
                reading.map(Into::into),
            )
            .into()
    }

    #[napi]
    pub fn filter_output(
        &mut self,
        text: Utf16String,
        alternate_screen: Option<String>,
        uses_mux: bool,
    ) -> OfficeLiveOutput {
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

    #[napi]
    pub fn record_client_exit(&mut self, docker_continuation: bool, has_pane: bool, stopped: bool) {
        self.terminal
            .record_client_exit(docker_continuation, has_pane, stopped);
    }

    #[napi]
    pub fn reset_pane(&mut self, hold_input: bool) {
        self.terminal.reset_pane(hold_input);
    }

    #[napi(getter)]
    pub fn closing(&self) -> bool {
        self.terminal.closing()
    }

    #[napi]
    pub fn mark_closing(&mut self, closing: bool) {
        self.terminal.mark_closing(closing);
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
    pub fn begin_lifecycle(&mut self) {
        self.terminal.begin_lifecycle();
    }

    #[napi]
    pub fn finish_lifecycle(&mut self, at: f64) {
        self.terminal.finish_lifecycle(at);
    }

    #[napi]
    pub fn observation(&self) -> Option<u32> {
        self.terminal.observation()
    }

    #[napi]
    pub fn confirms_ended(&self, observation: u32, dead: bool) -> bool {
        self.terminal.confirms_ended(observation, dead)
    }

    #[napi]
    pub fn take_clean_close(&mut self, confirming_reads: u32, closing: bool) -> bool {
        self.terminal.take_clean_close(confirming_reads, closing)
    }
}
