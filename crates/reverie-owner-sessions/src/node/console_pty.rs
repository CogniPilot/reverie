//! The console's direct Linux terminal and the retained legacy stop adapter.

mod observation;
mod output;
mod stop;

use super::provider_launch::{OfficeDirectPtyDispatch, OfficeProviderLaunch};
use napi::{
    Error, Result,
    bindgen_prelude::{Buffer, within_runtime_if_available},
};
use napi_derive::napi;
use observation::{DirectPtyExitCallback, Observation};
use output::{DirectPtyOutput, forward_output};
use reverie_contracts::js_json::{self, Value};
use reverie_core::worker_launch::TerminalSize;
use reverie_host::{
    console_pty::ConsolePty,
    terminal_pty::{DirectPty, DirectPtyLaunch},
};
use std::sync::Arc;
use stop::{StopAdmission, stop_console_child};

#[napi]
pub struct OfficeConsolePty {
    child: Arc<ConsolePty>,
    exit: ConsoleExit,
}

enum ConsoleExit {
    Legacy(Observation),
    Direct(Arc<Observation>),
}

/// The child and its one output observer belong to the same native launch.
/// Retain both through a stop, including an exit that clears the client slot.
#[derive(Clone)]
pub(super) struct DirectExit {
    child: Arc<ConsolePty>,
    observer: Arc<Observation>,
}

impl DirectExit {
    pub(super) fn matches(&self, original: &OfficeConsolePty) -> bool {
        Arc::ptr_eq(&self.child, &original.child)
            && matches!(&original.exit, ConsoleExit::Direct(exit) if Arc::ptr_eq(&self.observer, exit))
    }

    pub(super) fn confirmed(&self) -> bool {
        self.observer.delivered() && self.child.reaped()
    }
}

impl OfficeConsolePty {
    pub(super) fn direct_exit(&self) -> Option<DirectExit> {
        let ConsoleExit::Direct(observer) = &self.exit else {
            return None;
        };
        Some(DirectExit {
            child: Arc::clone(&self.child),
            observer: Arc::clone(observer),
        })
    }
}

impl ConsoleExit {
    fn observation(&self) -> &Observation {
        match self {
            Self::Legacy(observation) => observation,
            Self::Direct(observation) => observation,
        }
    }
}

#[napi]
pub fn office_capture_console_pty(pid: f64) -> Option<OfficeConsolePty> {
    if !(2.0..=f64::from(i32::MAX)).contains(&pid) || pid.fract() != 0.0 {
        return None;
    }
    ConsolePty::capture(pid as i32).map(|child| OfficeConsolePty {
        child: Arc::new(child),
        exit: ConsoleExit::Legacy(Observation::new()),
    })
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

    /// Report completion of the original legacy transport's exit callback.
    #[napi]
    pub fn observe_exit(&self) {
        if let ConsoleExit::Legacy(observation) = &self.exit {
            observation.acknowledge();
        }
    }

    #[napi]
    pub fn exit_confirmed(&self) -> bool {
        self.exit.observation().delivered() && self.reaped()
    }

    #[napi]
    pub async fn stop(&self, admit: StopAdmission, require_exit: Option<bool>) -> Result<bool> {
        let observed = require_exit
            .unwrap_or(false)
            .then(|| self.exit.observation().confirm());
        let drain = match self.exit {
            ConsoleExit::Legacy(_) => std::time::Duration::ZERO,
            ConsoleExit::Direct(_) => reverie_host::terminal_pty::DIRECT_EXIT_DRAIN,
        };
        stop_console_child(&self.child, &admit, observed, drain).await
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
    within_runtime_if_available(|| DirectPty::spawn(launch))
        .map(|pty| OfficeDirectPty {
            pty,
            observation: Arc::new(Observation::new()),
        })
        .map_err(io_error)
}

pub(super) fn prepare_direct_launch(wire: &str) -> Result<DirectPtyLaunch> {
    direct_launch(wire).ok_or_else(|| Error::from_reason("Invalid direct terminal recipe"))
}

fn direct_launch(wire: &str) -> Option<DirectPtyLaunch> {
    let Value::Object(recipe) = js_json::parse(wire, 8).ok()? else {
        return None;
    };
    if text(recipe.get("kind")?)? != "pty" {
        return None;
    }
    let Value::Array(command) = js_json::parse(&text(recipe.get("command")?)?, 4).ok()? else {
        return None;
    };
    let [binary, Value::Array(args)] = <[Value; 2]>::try_from(command).ok()? else {
        return None;
    };
    let Value::Object(environment) = recipe.get("environment")? else {
        return None;
    };
    Some(DirectPtyLaunch {
        binary: text(&binary)?.into(),
        args: args
            .iter()
            .map(|arg| text(arg).map(Into::into))
            .collect::<Option<_>>()?,
        cwd: text(recipe.get("cwd")?)?.into(),
        environment: environment
            .entries()
            .iter()
            .map(|(key, value)| Some((String::from_utf16_lossy(key).into(), text(value)?.into())))
            .collect::<Option<_>>()?,
        size: size(120, 40).ok()?,
    })
}

// Match Node's conversion to operating-system strings, including lone UTF-16 code units.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(units) => Some(String::from_utf16_lossy(units)),
        _ => None,
    }
}

#[napi]
pub struct OfficeDirectPty {
    pty: DirectPty,
    observation: Arc<Observation>,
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
        self.pty.pid()
    }

    #[napi]
    pub fn stop_authority(&self) -> Option<OfficeConsolePty> {
        self.pty.stop_authority().map(|child| OfficeConsolePty {
            child,
            exit: ConsoleExit::Direct(Arc::clone(&self.observation)),
        })
    }

    #[napi]
    pub async fn observe(
        &self,
        output: DirectPtyOutput,
        exit: DirectPtyExitCallback,
        strip_form_feed: Option<bool>,
    ) -> Result<()> {
        self.observation.begin()?;
        let output_error = forward_output(&self.pty, &output, strip_form_feed.unwrap_or(false))
            .await
            .err()
            .map(|error| error.to_string());
        let exit_code = match self.pty.exit_code().await {
            Ok(code) => code,
            Err(error) => {
                self.observation.unconfirmed();
                return Err(io_error(error));
            }
        };
        self.observation
            .publish(
                &exit,
                OfficeDirectPtyExit {
                    exit_code,
                    output_error,
                },
            )
            .await
    }

    #[napi]
    pub fn write(&self, bytes: Buffer) -> Result<()> {
        self.pty.write(bytes.to_vec()).map_err(io_error)
    }

    #[napi]
    pub fn resize(&self, cols: u32, rows: u32) -> Result<()> {
        self.pty.resize(size(cols, rows)?).map_err(io_error)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn direct_terminal_uses_the_acknowledged_arguments_directory_and_environment() {
        let wire = r#"{"kind":"pty","command":"[\"/synthetic/claude\",[\"one two\",\"\\ud800\"]]","cwd":"/synthetic/case","environment":{"LAUNCH_MARKER":"value with spaces"}}"#;
        let launch = direct_launch(wire).unwrap();
        assert_eq!(launch.binary, "/synthetic/claude");
        assert_eq!(
            launch.args,
            [OsString::from("one two"), OsString::from("\u{fffd}")]
        );
        assert_eq!(launch.cwd, std::path::Path::new("/synthetic/case"));
        assert_eq!(
            launch.environment,
            [(
                OsString::from("LAUNCH_MARKER"),
                OsString::from("value with spaces")
            )]
        );
        assert_eq!((launch.size.cols(), launch.size.rows()), (120, 40));
        assert!(direct_launch(&wire.replace("\"pty\"", "\"mux\"")).is_none());
        assert!(direct_launch(&wire.replace("\"value with spaces\"", "true")).is_none());
    }
}
