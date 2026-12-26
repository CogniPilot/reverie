//! Console configuration and effect callbacks for native worker command construction.
use napi::{
    Error, Result,
    bindgen_prelude::{Function, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::worker_launch::office_command::{
    self, BrokerSettings, Command, MuxRequest, MuxRoute, RecordedLaunch, Refusal, ViewerEndpoint,
    WorkerCommand,
};

#[napi(object)]
pub struct OfficeWorkerSettings {
    pub broker: Option<Utf16String>,
    pub viewer: Option<Utf16String>,
}

impl OfficeWorkerSettings {
    pub(super) fn settings(&self) -> BrokerSettings<'_> {
        BrokerSettings {
            broker: self.broker.as_deref(),
            viewer: self.viewer.as_deref(),
        }
    }
}

#[napi(object)]
pub struct OfficeWorkerCommand {
    pub session_id: Utf16String,
    pub cwd: Utf16String,
    pub command: Utf16String,
}

impl OfficeWorkerCommand {
    fn command(&self) -> Command<'_> {
        Command {
            session: &self.session_id,
            cwd: &self.cwd,
            text: &self.command,
        }
    }
}

#[napi(object)]
pub struct OfficeWorkerRecordedLaunch {
    pub attempt_id: String,
    pub socket: String,
}

impl OfficeWorkerRecordedLaunch {
    fn recorded(&self) -> Result<RecordedLaunch> {
        RecordedLaunch::new(&self.attempt_id, &self.socket).map_err(refuse)
    }
}

#[napi]
pub fn office_worker_mux_command(
    settings: OfficeWorkerSettings,
    command: OfficeWorkerCommand,
    attach_only: bool,
    launch: Option<OfficeWorkerRecordedLaunch>,
    bind: Option<Function<'_, (), String>>,
) -> Result<Utf16String> {
    let launch = launch
        .as_ref()
        .map(OfficeWorkerRecordedLaunch::recorded)
        .transpose()?;
    let request = match (launch.as_ref(), bind.is_some(), attach_only) {
        (Some(launch), false, false) => MuxRequest::Recorded(launch),
        (Some(_), _, _) => return Err(refuse(Refusal::ConflictingSelection)),
        (None, true, true) => MuxRequest::ProtectedViewer,
        (None, true, false) => MuxRequest::Protected,
        (None, false, true) => MuxRequest::Viewer,
        (None, false, false) => MuxRequest::Ordinary,
    };
    match office_command::mux_route(settings.settings(), request).map_err(refuse)? {
        MuxRoute::Local => Ok(command.command),
        MuxRoute::Broker(worker) => Ok(worker.shell(command.command()).into()),
        MuxRoute::Protected => {
            let bind = bind.ok_or_else(|| refuse(Refusal::ConflictingSelection))?;
            let reference: Vec<u16> = bind.call(())?.encode_utf16().collect();
            Ok(WorkerCommand::protected(&reference)
                .shell(command.command())
                .into())
        }
    }
}

#[napi(object)]
pub struct OfficeWorkerPtyLaunch {
    pub session_id: Utf16String,
    pub cwd: Utf16String,
    pub binary: Utf16String,
    pub args: Vec<Utf16String>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeWorkerPtyEnvironment {
    #[napi(js_name = "REVERIE_WORKER_SOCKET")]
    pub broker: Utf16String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeWorkerPtyCommand {
    pub binary: Utf16String,
    pub args: Vec<Utf16String>,
    pub env: Option<OfficeWorkerPtyEnvironment>,
}

#[napi]
pub fn office_worker_pty_command(
    settings: OfficeWorkerSettings,
    command: OfficeWorkerPtyLaunch,
    launch: Option<OfficeWorkerRecordedLaunch>,
) -> Result<OfficeWorkerPtyCommand> {
    let launch = launch
        .as_ref()
        .map(OfficeWorkerRecordedLaunch::recorded)
        .transpose()?;
    let planned = office_command::pty_command(
        settings.settings(),
        &command.session_id,
        &command.cwd,
        command.binary.to_vec(),
        command.args.into_iter().map(|word| word.to_vec()).collect(),
        launch.as_ref(),
    )
    .map_err(refuse)?;
    Ok(OfficeWorkerPtyCommand {
        binary: planned.binary.into(),
        args: planned.args.into_iter().map(Into::into).collect(),
        env: planned
            .broker_socket
            .map(|path| OfficeWorkerPtyEnvironment {
                broker: path.into(),
            }),
    })
}

#[napi]
pub fn office_capture_worker_viewer(
    settings: OfficeWorkerSettings,
    session_id: Utf16String,
) -> Option<OfficeWorkerViewerEndpoint> {
    ViewerEndpoint::capture(settings.settings(), session_id.to_vec())
        .map(OfficeWorkerViewerEndpoint)
}

#[napi]
pub struct OfficeWorkerViewerEndpoint(ViewerEndpoint);

#[napi]
impl OfficeWorkerViewerEndpoint {
    #[napi]
    pub fn assert_available(&self, session_id: Utf16String) -> Result<()> {
        self.0.check(&session_id).map_err(viewer_refusal)
    }

    #[napi]
    pub fn command(&self, command: OfficeWorkerCommand) -> Result<Utf16String> {
        self.0
            .command(command.command())
            .map(Into::into)
            .map_err(viewer_refusal)
    }
}

fn viewer_refusal(error: Refusal) -> Error {
    if error == Refusal::ViewerInvalid {
        Error::from_reason("viewer-endpoint-configuration-invalid")
    } else {
        refuse(error)
    }
}

pub(super) fn refuse(error: Refusal) -> Error {
    Error::from_reason(match error {
        Refusal::ViewerUnavailable => "viewer-endpoint-custody-unavailable",
        Refusal::ViewerInvalid => {
            "The configured worker viewer socket must be an absolute Unix socket path"
        }
        Refusal::ViewerNeedsBroker => {
            "Viewer reconnection requires the configured native worker broker"
        }
        Refusal::ResourceNeedsBroker => {
            "Resource replacement requires the configured native worker broker"
        }
        Refusal::ResourceViewer => "Private resource worker launch is unavailable or changed",
        Refusal::ConflictingSelection => {
            "Ordinary launch intent cannot select protected/viewer execution"
        }
        Refusal::RecordedEndpointUnavailable => "Original native launch endpoint is unavailable",
    })
}
