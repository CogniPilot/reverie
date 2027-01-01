//! Node transport for the application-owned direct terminal.
mod observation;
mod output;
mod stop;

use super::provider_launch::{OfficeDirectPtyDispatch, OfficeProviderLaunch};
use napi::{
    Error, Result,
    bindgen_prelude::{Buffer, within_runtime_if_available},
};
use napi_derive::napi;
use observation::DirectPtyExitCallback;
use output::{DirectPtyOutput, NodeTerminalEvents};
pub(super) use reverie_application::office_sessions::console_terminal::DirectExit;
use reverie_application::office_sessions::console_terminal::{
    self, ConsoleTerminal, DirectTerminal, ObserveError,
};
use reverie_core::worker_launch::TerminalSize;
use reverie_host::terminal_pty::DirectPtyLaunch;
use stop::{ConsoleAdmission, StopAdmission, stop_error};

#[napi]
pub struct OfficeConsolePty {
    pub(super) child: ConsoleTerminal,
}

impl OfficeConsolePty {
    pub(super) fn direct_exit(&self) -> Option<DirectExit> {
        self.child.direct_exit()
    }
}

#[napi]
pub fn office_capture_console_pty(pid: f64) -> Option<OfficeConsolePty> {
    if !(2.0..=f64::from(i32::MAX)).contains(&pid) || pid.fract() != 0.0 {
        return None;
    }
    ConsoleTerminal::capture(pid as i32).map(|child| OfficeConsolePty { child })
}

#[napi]
impl OfficeConsolePty {
    #[napi]
    pub fn current(&self) -> bool {
        self.child.current()
    }

    #[napi]
    pub fn reaped(&self) -> bool {
        self.child.reaped()
    }

    #[napi]
    pub fn observe_exit(&self) {
        self.child.observe_exit();
    }

    #[napi]
    pub fn exit_confirmed(&self) -> bool {
        self.child.exit_confirmed()
    }

    #[napi]
    pub async fn stop(&self, admit: StopAdmission, require_exit: Option<bool>) -> Result<bool> {
        self.child
            .stop(&ConsoleAdmission(&admit), require_exit.unwrap_or(false))
            .await
            .map_err(stop_error)
    }
}

#[napi]
pub fn office_spawn_direct_pty(
    wire: String,
    publication: &mut OfficeProviderLaunch,
    dispatch: Option<&mut OfficeDirectPtyDispatch>,
) -> Result<OfficeDirectPty> {
    let launch = if let Some(dispatch) = dispatch {
        publication.take_reserved_direct_pty(&wire, dispatch)?;
        dispatch.launch.take().ok_or_else(|| {
            Error::from_reason("Original direct terminal launch was already issued")
        })?
    } else {
        let launch = prepare_direct_launch(&wire)?;
        publication.take_direct_pty(&wire)?;
        launch
    };
    within_runtime_if_available(|| DirectTerminal::spawn(launch))
        .map(|terminal| OfficeDirectPty { terminal })
        .map_err(io_error)
}

pub(super) fn prepare_direct_launch(wire: &str) -> Result<DirectPtyLaunch> {
    console_terminal::prepare_launch(wire)
        .ok_or_else(|| Error::from_reason("Invalid direct terminal recipe"))
}

#[napi]
pub struct OfficeDirectPty {
    terminal: DirectTerminal,
}

#[napi(object, object_from_js = false)]
pub struct OfficeDirectPtyExit {
    pub exit_code: i32,
    pub output_error: Option<String>,
}

#[napi]
impl OfficeDirectPty {
    #[napi(getter)]
    pub fn pid(&self) -> u32 {
        self.terminal.pid()
    }

    #[napi]
    pub fn stop_authority(&self) -> Option<OfficeConsolePty> {
        self.terminal
            .stop_authority()
            .map(|child| OfficeConsolePty { child })
    }

    #[napi]
    pub async fn observe(
        &self,
        output: DirectPtyOutput,
        exit: DirectPtyExitCallback,
        strip_form_feed: Option<bool>,
    ) -> Result<()> {
        self.terminal
            .observe(
                &NodeTerminalEvents {
                    output: &output,
                    exit: &exit,
                },
                strip_form_feed.unwrap_or(false),
            )
            .await
            .map_err(|error| match error {
                ObserveError::AlreadyObserved => {
                    Error::from_reason("Direct terminal already has an observer")
                }
                ObserveError::Io(error) => io_error(error),
                ObserveError::Publication(error) => error,
                ObserveError::ExitUnconfirmed => {
                    Error::from_reason("Direct terminal exit publication did not settle")
                }
            })
    }

    #[napi]
    pub fn write(&self, bytes: Buffer) -> Result<()> {
        self.terminal.write(bytes.to_vec()).map_err(io_error)
    }

    #[napi]
    pub fn resize(&self, cols: u32, rows: u32) -> Result<()> {
        self.terminal.resize(size(cols, rows)?).map_err(io_error)
    }
}

fn size(cols: u32, rows: u32) -> Result<TerminalSize> {
    let invalid = |_| Error::from_reason("Invalid terminal dimensions");
    TerminalSize::try_new(
        u16::try_from(cols).map_err(invalid)?,
        u16::try_from(rows).map_err(invalid)?,
    )
    .map_err(|_| Error::from_reason("Invalid terminal dimensions"))
}

fn io_error(error: std::io::Error) -> Error {
    Error::from_reason(format!("Direct terminal: {error}"))
}
