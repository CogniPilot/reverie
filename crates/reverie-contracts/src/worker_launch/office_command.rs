//! Build the exact worker command from the Office's selected launch transport.
use reverie_core::ids::NativeOperationId;

const WORKER: &str = "reverie-worker-exec";
const SOCKET_ENV: &str = "REVERIE_WORKER_SOCKET";

pub(crate) fn valid_worker_socket(path: &str) -> bool {
    path.starts_with('/') && path.len() < 108 && !path.contains(['\0', '\r', '\n'])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    ViewerUnavailable,
    ViewerInvalid,
    ViewerNeedsBroker,
    ResourceNeedsBroker,
    ResourceViewer,
    ConflictingSelection,
    RecordedEndpointUnavailable,
}

#[derive(Clone, Copy)]
pub struct BrokerSettings<'a> {
    pub broker: Option<&'a [u16]>,
    pub viewer: Option<&'a [u16]>,
}

impl<'a> BrokerSettings<'a> {
    fn broker(self) -> Option<&'a [u16]> {
        self.broker.filter(|path| !path.is_empty())
    }

    fn viewer(self) -> Option<&'a [u16]> {
        self.viewer.filter(|path| !path.is_empty())
    }
}

/// Selector data from an existing provider publication.
pub struct RecordedLaunch {
    attempt: Vec<u16>,
    endpoint: Vec<u16>,
}

impl RecordedLaunch {
    pub fn new(attempt: &str, endpoint: &str) -> Result<Self, Refusal> {
        if !valid_worker_socket(endpoint) || NativeOperationId::parse(attempt).is_err() {
            return Err(Refusal::RecordedEndpointUnavailable);
        }
        Ok(Self {
            attempt: text(attempt),
            endpoint: text(endpoint),
        })
    }
}

pub struct ViewerEndpoint {
    session: Vec<u16>,
    path: Option<Vec<u16>>,
}

impl ViewerEndpoint {
    /// Keep the original choice for this viewer. Invalid configuration can
    /// still be observed later as a refusal on the same subject.
    pub fn capture(settings: BrokerSettings<'_>, session: Vec<u16>) -> Option<Self> {
        let broker = settings.broker()?;
        let path = settings.viewer().unwrap_or(broker);
        Some(Self {
            session,
            path: valid_worker_socket(&String::from_utf16_lossy(path)).then(|| path.to_vec()),
        })
    }

    pub fn check(&self, session: &[u16]) -> Result<(), Refusal> {
        self.path_for(session).map(|_| ())
    }

    pub fn command(&self, command: Command<'_>) -> Result<Vec<u16>, Refusal> {
        let path = self.path_for(command.session)?;
        Ok(WorkerCommand(Selection::Viewer(Some(path))).shell(command))
    }

    fn path_for(&self, session: &[u16]) -> Result<&[u16], Refusal> {
        if self.session != session {
            return Err(Refusal::ViewerUnavailable);
        }
        self.path.as_deref().ok_or(Refusal::ViewerInvalid)
    }
}

#[derive(Clone, Copy)]
pub struct Command<'a> {
    pub session: &'a [u16],
    pub cwd: &'a [u16],
    pub text: &'a [u16],
}

pub enum MuxRequest<'a> {
    Ordinary,
    Recorded(&'a RecordedLaunch),
    Viewer,
    Protected,
    ProtectedViewer,
}

pub enum MuxRoute<'a> {
    Local,
    Broker(WorkerCommand<'a>),
    Protected,
}

pub fn mux_route<'a>(
    settings: BrokerSettings<'a>,
    request: MuxRequest<'a>,
) -> Result<MuxRoute<'a>, Refusal> {
    let configured = settings.broker().is_some();
    match request {
        MuxRequest::Ordinary if !configured => Ok(MuxRoute::Local),
        MuxRequest::Ordinary => Ok(MuxRoute::Broker(WorkerCommand(Selection::Ordinary))),
        MuxRequest::Recorded(_) if !configured => Err(Refusal::RecordedEndpointUnavailable),
        MuxRequest::Recorded(launch) => {
            Ok(MuxRoute::Broker(WorkerCommand(Selection::Recorded(launch))))
        }
        MuxRequest::Protected | MuxRequest::ProtectedViewer if !configured => {
            Err(Refusal::ResourceNeedsBroker)
        }
        MuxRequest::Protected => Ok(MuxRoute::Protected),
        MuxRequest::ProtectedViewer => Err(Refusal::ResourceViewer),
        MuxRequest::Viewer if !configured && settings.viewer().is_some() => {
            Err(Refusal::ViewerNeedsBroker)
        }
        MuxRequest::Viewer if !configured => Err(Refusal::ViewerUnavailable),
        MuxRequest::Viewer => {
            let path = settings.viewer();
            if path.is_some_and(|path| !valid_worker_socket(&String::from_utf16_lossy(path))) {
                return Err(Refusal::ViewerInvalid);
            }
            Ok(MuxRoute::Broker(WorkerCommand(Selection::Viewer(path))))
        }
    }
}

enum Selection<'a> {
    Ordinary,
    Recorded(&'a RecordedLaunch),
    Viewer(Option<&'a [u16]>),
    Protected(&'a [u16]),
}

pub struct WorkerCommand<'a>(Selection<'a>);

impl<'a> WorkerCommand<'a> {
    /// The reference is returned by the Office's command-binding authority.
    pub fn protected(reference: &'a [u16]) -> Self {
        Self(Selection::Protected(reference))
    }

    pub fn shell(&self, command: Command<'_>) -> Vec<u16> {
        let mut output = text("exec ");
        if let Some(endpoint) = self.endpoint() {
            output.extend("env ".encode_utf16());
            output.extend(SOCKET_ENV.encode_utf16());
            output.push(u16::from(b'='));
            quote(&mut output, endpoint);
            output.push(u16::from(b' '));
        }
        output.extend(WORKER.encode_utf16());
        for argument in self.arguments(command) {
            output.push(u16::from(b' '));
            match argument {
                Argument::Flag(flag) => output.extend(flag.encode_utf16()),
                Argument::Data(word) => quote(&mut output, word),
            }
        }
        output
    }

    fn endpoint(&self) -> Option<&'a [u16]> {
        match self.0 {
            Selection::Recorded(launch) => Some(&launch.endpoint),
            Selection::Viewer(path) => path,
            Selection::Ordinary | Selection::Protected(_) => None,
        }
    }

    fn arguments<'b>(&'b self, command: Command<'b>) -> Vec<Argument<'b>> {
        use Argument::{Data, Flag};
        let mut result = match self.0 {
            Selection::Ordinary => Vec::new(),
            Selection::Recorded(launch) => vec![Flag("--attempt-id"), Data(&launch.attempt)],
            Selection::Viewer(_) => vec![Flag("--attach-only")],
            Selection::Protected(reference) => vec![Flag("--resource-ref"), Data(reference)],
        };
        result.extend([
            Flag("--session-id"),
            Data(command.session),
            Flag("--cwd"),
            Data(command.cwd),
            Flag("--command"),
            Data(command.text),
        ]);
        result
    }
}

enum Argument<'a> {
    Flag(&'static str),
    Data(&'a [u16]),
}

impl Argument<'_> {
    fn into_units(self) -> Vec<u16> {
        match self {
            Self::Flag(flag) => text(flag),
            Self::Data(value) => value.to_vec(),
        }
    }
}

pub struct PtyCommand {
    pub binary: Vec<u16>,
    pub args: Vec<Vec<u16>>,
    pub broker_socket: Option<Vec<u16>>,
}

pub fn pty_command(
    settings: BrokerSettings<'_>,
    session: &[u16],
    cwd: &[u16],
    binary: Vec<u16>,
    args: Vec<Vec<u16>>,
    recorded: Option<&RecordedLaunch>,
) -> Result<PtyCommand, Refusal> {
    let route = mux_route(
        settings,
        recorded.map_or(MuxRequest::Ordinary, MuxRequest::Recorded),
    )?;
    let MuxRoute::Broker(worker) = route else {
        return Ok(PtyCommand {
            binary,
            args,
            broker_socket: None,
        });
    };
    let mut command = Vec::new();
    quote(&mut command, &binary);
    for arg in args {
        command.push(u16::from(b' '));
        quote(&mut command, &arg);
    }
    Ok(PtyCommand {
        binary: text(WORKER),
        args: worker
            .arguments(Command {
                session,
                cwd,
                text: &command,
            })
            .into_iter()
            .map(Argument::into_units)
            .collect(),
        broker_socket: worker.endpoint().map(<[u16]>::to_vec),
    })
}

fn quote(output: &mut Vec<u16>, value: &[u16]) {
    const APOSTROPHE: u16 = b'\'' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    output.push(APOSTROPHE);
    for &unit in value {
        if unit == APOSTROPHE {
            output.extend([APOSTROPHE, BACKSLASH, APOSTROPHE, APOSTROPHE]);
        } else {
            output.push(unit);
        }
    }
    output.push(APOSTROPHE);
}

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[cfg(test)]
mod tests;
