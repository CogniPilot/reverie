//! Authenticated reads of a registered Office pane.
mod holds;
mod input;
mod provider_events;
mod registry;
mod resize;
mod shell;
mod stream;
mod wait_output;

pub(super) use provider_events::{WaitSignalRoute, is_provider_hook};
pub(super) use stream::{STREAM_LIFETIME, stream_id};
pub(super) use wait_output::WaitOutputRoute;

use super::{
    Office, Problem, Reply,
    headers::{form_arguments, path_component},
    response,
};
use hyper::{
    Method, Request, Uri,
    body::{Bytes, Incoming},
    header::HeaderValue,
};
use registry::{LiveRegistration, Probe};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_contracts::terminal_api::{SESSION_PREFIX, SNAPSHOT_SUFFIX};
use reverie_contracts::terminal_lane_v1::Registration;
use reverie_core::terminal_response::{
    ControlPolicy, ReplayCapture, ReplayInput, ReplayRequest, ReplayResponse, ReplayText,
};
use reverie_host::tmux_observation::{
    PaneCaptures, PaneFrame, RegisteredPane, ReplayMode, office_socket_name, registered_live_pane,
};
use reverie_store::{
    mux_metadata::{SavedMuxSessions, SavedPaneBinding},
    office_settings::TerminalLimits,
};
use serde_json::Value as QueryValue;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex, OwnedSemaphorePermit, Semaphore, mpsc},
    task::spawn_blocking,
};

const NOT_FOUND: Problem = Problem::new(404, "Session not found");
const UNAVAILABLE: Problem = Problem::new(503, "Terminal history is unavailable");
const CHANGED: Problem = Problem::new(409, "Session pane could not be confirmed");

pub(super) enum TerminalCommand {
    Provider(holds::ProviderRoute),
    Resize(String),
    Input(input::Route),
    Shell(shell::ShellRoute),
}

impl TerminalCommand {
    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if let Some(route) = holds::ProviderRoute::at(method, uri) {
            return Some(Self::Provider(route));
        }
        if let Some(id) = resize::resize_id(method, uri) {
            return Some(Self::Resize(id.to_owned()));
        }
        if let Some(route) = shell::ShellRoute::at(method, uri) {
            return Some(Self::Shell(route));
        }
        input::Route::at(method, uri).map(Self::Input)
    }
}

pub(super) struct TerminalReads {
    captures: PaneCaptures,
    requests: Arc<Semaphore>,
    submissions: Arc<Semaphore>,
    streams: Arc<Semaphore>,
    wait_timing: wait_output::Timing,
    provider_events: provider_events::Events,
    recovery: Mutex<holds::Recoveries>,
    shells: shell::Shells,
}

impl Default for TerminalReads {
    fn default() -> Self {
        Self {
            captures: PaneCaptures::default(),
            requests: Arc::new(Semaphore::new(4)),
            submissions: Arc::new(Semaphore::new(4)),
            streams: Arc::new(Semaphore::new(4)),
            wait_timing: wait_output::Timing::installed(),
            provider_events: provider_events::Events::default(),
            recovery: Mutex::default(),
            shells: shell::Shells::default(),
        }
    }
}

pub(super) struct Route<'a> {
    id: &'a str,
    query: Option<&'a str>,
}

impl<'a> Route<'a> {
    pub(super) fn at(method: &Method, uri: &'a Uri) -> Option<Self> {
        if method != Method::GET {
            return None;
        }
        Some(Self {
            id: route_id(uri, SNAPSHOT_SUFFIX)?,
            query: uri.query(),
        })
    }

    fn request(&self, limits: &TerminalLimits) -> Result<ReplayRequest, Problem> {
        let query =
            form_arguments(self.query).ok_or(Problem::new(400, "Invalid terminal query"))?;
        let string = |key| query.get(key).and_then(QueryValue::as_str);
        let tail: Option<Vec<u16>> = query
            .get("tail")
            .and_then(|value| match value {
                QueryValue::Array(values) => values.first().and_then(QueryValue::as_str),
                value => value.as_str(),
            })
            .map(|value| value.encode_utf16().collect());
        Ok(ReplayRequest::new(
            string("full"),
            string("lines"),
            tail.as_deref(),
            string("alt"),
            limits.history_lines,
            limits.buffer_units as usize,
        ))
    }
}

fn route_id<'a>(uri: &'a Uri, suffix: &str) -> Option<&'a str> {
    let id = uri
        .path()
        .strip_prefix(SESSION_PREFIX)?
        .strip_suffix(suffix)?;
    (!id.contains('/')).then_some(id)
}

fn session_id(raw: &str) -> Result<String, Problem> {
    path_component(raw, 512)
        .filter(|id| !id.is_empty() && !id.contains(['/', '\\', '\0']))
        .ok_or(NOT_FOUND)
}

impl Office {
    pub(super) async fn terminal_command(
        self: &Arc<Self>,
        command: TerminalCommand,
        same_origin: bool,
        token: Option<&str>,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        match command {
            TerminalCommand::Provider(route) => {
                self.provider_hold(route, same_origin, token, request).await
            }
            TerminalCommand::Resize(id) => {
                self.resize_terminal(&id, same_origin, token, request).await
            }
            TerminalCommand::Input(route) => {
                self.terminal_input(route, same_origin, token, request, long_response)
                    .await
            }
            TerminalCommand::Shell(route) => self.shell_request(route, same_origin, token).await,
        }
    }

    pub(super) async fn terminal_read(
        &self,
        route: Route<'_>,
        token: Option<&str>,
    ) -> Result<Reply, Problem> {
        let started = Instant::now();
        self.require_mux_owner(token).await?;
        let id = session_id(route.id)?;
        let permit = self
            .terminals
            .requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| UNAVAILABLE)?;
        let lookup = id.clone();
        let probe = self.pane_probe(&id).await;
        let (binding, limits) = self
            .reader
            .read_from(move |root| {
                let saved = SavedMuxSessions::read(root).map_err(|_| ())?;
                let limits = TerminalLimits::read(root).map_err(|_| ())?;
                Ok((saved.pane_binding(&lookup), limits))
            })
            .await
            .map_err(|_| UNAVAILABLE)?;
        let Some(binding) = binding else {
            self.require_mux_owner(token).await?;
            self.terminals.recovery.lock().await.panes.missing(probe);
            return Err(NOT_FOUND);
        };
        let mut request = route.request(&limits)?;
        let capture_started = Instant::now();
        let registration = self.terminal_registration(&id, &binding)?;
        let (pane, frame) = self
            .capture_snapshot(
                &id,
                &binding,
                probe,
                &mut request,
                limits.buffer_units,
                token,
            )
            .await?;
        let prepare_started = Instant::now();
        let remote = binding.remote;
        let body = spawn_blocking(move || render(&request, frame, remote, permit))
            .await
            .map_err(|_| UNAVAILABLE)?;
        self.confirm_snapshot(&id, &pane, token).await?;
        self.confirm_terminal_registration(&id, &binding, registration.as_ref())?;
        let mut reply = response(200, Bytes::from_owner(body));
        let timing = format!(
            "capture;dur={:.1}, prepare;dur={:.1}, total;dur={:.1}",
            prepare_started
                .duration_since(capture_started)
                .as_secs_f64()
                * 1000.0,
            prepare_started.elapsed().as_secs_f64() * 1000.0,
            started.elapsed().as_secs_f64() * 1000.0,
        );
        reply.headers_mut().insert(
            "server-timing",
            HeaderValue::from_str(&timing).map_err(|_| UNAVAILABLE)?,
        );
        Ok(reply)
    }

    async fn terminal_binding(&self, id: &str) -> Result<Option<SavedPaneBinding>, Problem> {
        let id = id.to_owned();
        self.reader
            .read_from(move |root| {
                SavedMuxSessions::read(root)
                    .map(|saved| saved.pane_binding(&id))
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| UNAVAILABLE)
    }

    fn terminal_registration(
        &self,
        id: &str,
        binding: &SavedPaneBinding,
    ) -> Result<Option<Registration>, Problem> {
        self.office_terminals
            .mux()
            .map(|mux| mux.registration_for_binding(id, binding).ok_or(CHANGED))
            .transpose()
    }

    fn confirm_terminal_registration(
        &self,
        id: &str,
        binding: &SavedPaneBinding,
        original: Option<&Registration>,
    ) -> Result<(), Problem> {
        (self.terminal_registration(id, binding)?.as_ref() == original)
            .then_some(())
            .ok_or(CHANGED)
    }

    async fn capture_snapshot(
        &self,
        id: &str,
        binding: &SavedPaneBinding,
        probe: Probe,
        request: &mut ReplayRequest,
        units: u32,
        token: Option<&str>,
    ) -> Result<(LiveRegistration, PaneFrame), Problem> {
        let existing = self
            .terminals
            .recovery
            .lock()
            .await
            .panes
            .for_binding(id, binding);
        let pane = match existing {
            Some(current) => current,
            None => self
                .observe_terminal(id, binding, probe, token)
                .await?
                .ok_or(CHANGED)?,
        };
        match self.terminals.capture(&pane, request, units).await {
            Ok(frame) => Ok((pane, frame)),
            Err(problem) => {
                if problem.status == CHANGED.status {
                    let probe = self.pane_probe(id).await;
                    let _ = self.observe_terminal(id, binding, probe, token).await;
                }
                Err(problem)
            }
        }
    }

    async fn confirm_snapshot(
        &self,
        id: &str,
        pane: &LiveRegistration,
        token: Option<&str>,
    ) -> Result<(), Problem> {
        let (saved, live) = tokio::join!(self.terminal_binding(id), pane.pane.processes_current());
        self.require_mux_owner(token).await?;
        let mut recovery = self.terminals.recovery.lock().await;
        if saved?.as_ref() != Some(&pane.binding)
            || !live
            || recovery.panes.input(id, pane).is_none()
        {
            recovery.panes.retire(id, pane);
            return Err(CHANGED);
        }
        Ok(())
    }

    async fn confirm_terminal(
        &self,
        id: &str,
        original: &LiveRegistration,
        token: Option<&str>,
    ) -> Result<(), Problem> {
        let probe = self.pane_probe(id).await;
        if self
            .observe_terminal(id, &original.binding, probe, token)
            .await?
            .as_ref()
            != Some(original)
        {
            return Err(CHANGED);
        }
        Ok(())
    }

    async fn observe_terminal(
        &self,
        id: &str,
        binding: &SavedPaneBinding,
        probe: Probe,
        token: Option<&str>,
    ) -> Result<Option<LiveRegistration>, Problem> {
        let live =
            registered_live_pane(&office_socket_name(), &binding.mux_name, binding.pid).await;
        let current = self.terminal_binding(id).await?;
        self.require_mux_owner(token).await?;
        if current.as_ref() != Some(binding) {
            self.terminals
                .recovery
                .lock()
                .await
                .panes
                .revoke(probe, binding);
            return Err(CHANGED);
        }
        self.complete_pane_probe(probe, live.map(|pane| (binding.clone(), pane)))
            .await
    }

    async fn pane_probe(&self, id: &str) -> Probe {
        self.terminals.recovery.lock().await.panes.probe(id)
    }

    async fn complete_pane_probe(
        &self,
        probe: Probe,
        observed: Option<(SavedPaneBinding, RegisteredPane)>,
    ) -> Result<Option<LiveRegistration>, Problem> {
        self.terminals
            .recovery
            .lock()
            .await
            .panes
            .finish(probe, observed)
            .ok_or(CHANGED)
    }
}

impl TerminalReads {
    async fn capture(
        &self,
        pane: &LiveRegistration,
        request: &mut ReplayRequest,
        units: u32,
    ) -> Result<PaneFrame, Problem> {
        let socket = office_socket_name();
        let capture = |mode| self.captures.replay_registered(&socket, &pane.pane, mode);
        let mode = match request.history_lines() {
            Some(_) if pane.binding.remote => {
                return Err(Problem::new(503, "Remote scrollback is unavailable"));
            }
            Some(lines) => ReplayMode::Scrollback {
                lines,
                max_bytes: units,
                remote: None,
            },
            None => ReplayMode::Visible,
        };
        let frame = capture(mode).await.ok_or(CHANGED)?;
        let alternate = frame.geometry.as_ref().and_then(|size| size.alternate_on) == Some(true);
        if request.switch_to_recording(alternate, false) {
            return capture(ReplayMode::Visible).await.ok_or(CHANGED);
        }
        Ok(frame)
    }
}

struct TerminalBody {
    bytes: Vec<u8>,
    _permit: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for TerminalBody {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

fn render(
    request: &ReplayRequest,
    frame: PaneFrame,
    remote: bool,
    permit: OwnedSemaphorePermit,
) -> TerminalBody {
    let PaneFrame { text, geometry } = frame;
    let units: Vec<_> = text.encode_utf16().collect();
    drop(text);
    let replay = request.compose(ReplayInput {
        recording: ReplayText::Units(&[]),
        capture: Some(ReplayCapture {
            text: ReplayText::Units(&units),
            size: geometry.as_ref().map(|size| (size.cols, size.rows)),
            history_lines: geometry.and_then(|size| size.history_lines),
        }),
        remote,
        controls: ControlPolicy::AlternateScreen,
        collapse_redraws: false,
    });
    drop(units);
    let data = response_fields(replay);
    let mut value = Object::default();
    value.set("success", Value::Bool(true));
    value.set("data", Value::Object(data));
    let mut json = String::new();
    js_json::stringify(&Value::Object(value), &mut json);
    TerminalBody {
        bytes: json.into_bytes(),
        _permit: permit,
    }
}

pub(super) fn response_fields(replay: ReplayResponse) -> Object {
    let mut data = Object::default();
    data.set(
        "source",
        Value::String(replay.source.as_str().encode_utf16().collect()),
    );
    data.set("fullSize", Value::Number(replay.full_size as f64));
    data.set("retainedBytes", Value::Number(replay.buffer.len() as f64));
    data.set("truncated", Value::Bool(replay.truncation.is_some()));
    data.set(
        "truncationReason",
        replay.truncation.map_or(Value::Null, |reason| {
            Value::String(reason.as_str().encode_utf16().collect())
        }),
    );
    data.set("historyLinesCut", Value::Bool(replay.history_lines_cut));
    data.set("terminalBuffer", Value::String(replay.buffer));
    if let Some((cols, rows)) = replay.capture_size {
        data.set("captureCols", Value::Number(f64::from(cols)));
        data.set("captureRows", Value::Number(f64::from(rows)));
    }
    if let Some(lines) = replay.pane_history_lines {
        data.set("paneHistoryLines", Value::Number(f64::from(lines)));
    }
    data
}
