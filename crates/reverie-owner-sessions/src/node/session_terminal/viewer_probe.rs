use super::{OfficePaneOperation, OfficeSessionTerminal};
use crate::node::{deadline::Deadline, terminal_panes::observed_liveness};
use napi::bindgen_prelude::{Either, Utf16String};
use napi_derive::napi;
use reverie_core::session_terminal::{
    VIEWER_POLL_MS, ViewerProbe, ViewerProbeMode, ViewerProbeOutcome, ViewerProbeStep,
    ViewerReconnect, ViewerReconnectAction,
};
use std::time::Duration;
use tokio::sync::watch;

#[napi]
pub struct OfficeViewerProbe(ViewerProbe);

#[napi]
pub struct OfficeViewerReconnect(ViewerReconnect);

#[napi(object, object_to_js = false)]
pub struct OfficeViewerProbeConfig {
    pub diagnostic_started_at: Option<f64>,
    pub composer: Option<Utf16String>,
    pub monotonic: f64,
}

#[napi]
pub struct OfficeViewerProbeRetry {
    deadline: Deadline,
    _cancel: watch::Sender<()>,
}

#[napi]
impl OfficeViewerProbeRetry {
    #[napi(getter)]
    pub fn delay_ms(&self) -> u32 {
        VIEWER_POLL_MS
    }

    #[napi]
    pub async fn wait(&self) -> bool {
        self.deadline.wait().await
    }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn begin_viewer_reconnect(
        &mut self,
        operation: &OfficePaneOperation,
        requires_registration: bool,
    ) -> Option<OfficeViewerReconnect> {
        self.terminal
            .begin_viewer_reconnect(&operation.operation, requires_registration)
            .map(OfficeViewerReconnect)
    }

    #[napi]
    pub fn observe_viewer_reconnect(
        &self,
        reconnect: &mut OfficeViewerReconnect,
        state: String,
        pid: Option<f64>,
    ) -> Option<String> {
        let pane = observed_liveness(&state, pid);
        self.terminal
            .observe_viewer_reconnect(&mut reconnect.0, pane)
            .map(|action| match action {
                ViewerReconnectAction::AttachCurrent => "attach-current".into(),
                ViewerReconnectAction::RespawnEnded => "respawn-ended".into(),
            })
    }

    #[napi]
    pub fn acknowledge_viewer_respawn(
        &self,
        reconnect: &mut OfficeViewerReconnect,
        pid: Option<f64>,
    ) -> bool {
        self.terminal
            .acknowledge_viewer_respawn(&mut reconnect.0, pid)
    }

    #[napi]
    pub fn claim_viewer_reconnect_attachment(
        &self,
        reconnect: &mut OfficeViewerReconnect,
        registered_pid: Option<f64>,
    ) -> bool {
        self.terminal
            .claim_viewer_reconnect_attachment(&mut reconnect.0, registered_pid)
    }

    #[napi]
    pub fn finish_viewer_reconnect_attachment(
        &self,
        reconnect: &mut OfficeViewerReconnect,
        config: OfficeViewerProbeConfig,
    ) -> Option<OfficeViewerProbe> {
        let mode = match config.diagnostic_started_at {
            Some(started_at) => ViewerProbeMode::Inspect { started_at },
            None => ViewerProbeMode::Repair {
                composer: config
                    .composer
                    .map(|text| text.to_vec())
                    .unwrap_or_default(),
            },
        };
        self.terminal
            .finish_viewer_reconnect_attachment(&mut reconnect.0, mode, config.monotonic)
            .map(OfficeViewerProbe)
    }

    #[napi]
    pub fn viewer_probe_can_read(
        &self,
        probe: &OfficeViewerProbe,
        observed_pid: Option<f64>,
        monotonic: f64,
    ) -> bool {
        self.terminal
            .viewer_probe_can_read(&probe.0, observed_pid, monotonic)
    }

    #[napi]
    pub fn observe_viewer_probe(
        &self,
        probe: &mut OfficeViewerProbe,
        observed_pid: f64,
        screen: Option<Utf16String>,
        working: bool,
        monotonic: f64,
    ) -> Either<String, OfficeViewerProbeRetry> {
        let screen = screen.as_deref().unwrap_or_default();
        match self.terminal.observe_viewer_probe(
            &mut probe.0,
            observed_pid,
            screen,
            working,
            monotonic,
        ) {
            ViewerProbeStep::Refused => Either::A("refused".into()),
            ViewerProbeStep::Revalidate => Either::A("revalidate".into()),
            ViewerProbeStep::Retry => {
                let (_cancel, deadline) =
                    Deadline::start(Duration::from_millis(u64::from(VIEWER_POLL_MS)));
                Either::B(OfficeViewerProbeRetry { deadline, _cancel })
            }
        }
    }

    #[napi]
    pub fn finish_viewer_probe(
        &mut self,
        probe: &mut OfficeViewerProbe,
        observed_pid: Option<f64>,
        monotonic: f64,
    ) -> Option<String> {
        let result =
            match self
                .terminal
                .finish_viewer_probe(&mut probe.0, observed_pid, monotonic)?
            {
                ViewerProbeOutcome::Inspection => "inspection",
                ViewerProbeOutcome::Ready => "ready",
                ViewerProbeOutcome::Working => "working",
            };
        Some(result.into())
    }
}
