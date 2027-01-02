//! Own a direct terminal, its observer and the original child-stop proof.
mod observation;
mod output;
mod recipe;
mod stop;
#[cfg(test)]
mod tests;

pub use observation::ExitPublication;
use observation::Observation;
pub use recipe::prepare_launch;
use reverie_core::worker_launch::TerminalSize;
use reverie_host::{
    console_pty::ConsolePty,
    terminal_pty::{DirectPty, DirectPtyLaunch},
};
use std::{fmt::Display, future::Future, io, sync::Arc, time::Duration};
pub use stop::{Admission, StopError};

/// Deliver output in order and settle exit on its receiving turn.
pub trait TerminalEvents {
    type Error: Display;

    fn output(&self, text: String) -> impl Future<Output = Result<(), Self::Error>> + Send;

    fn exit(
        &self,
        event: TerminalExit,
        publication: ExitPublication,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

pub struct TerminalExit {
    pub exit_code: i32,
    pub output_error: Option<OutputError>,
}

#[derive(Debug)]
pub enum OutputError {
    Io(io::Error),
    Delivery(String),
}

#[derive(Debug)]
pub enum ObserveError<E> {
    AlreadyObserved,
    Io(io::Error),
    Publication(E),
    ExitUnconfirmed,
}

pub struct DirectTerminal {
    pty: DirectPty,
    observation: Arc<Observation>,
}

pub struct ConsoleTerminal {
    child: Arc<ConsolePty>,
    exit: ConsoleExit,
}

enum ConsoleExit {
    Legacy(Observation),
    Direct(Arc<Observation>),
}

/// Retain the same child and observer after the client slot clears.
#[derive(Clone)]
pub struct DirectExit {
    child: Arc<ConsolePty>,
    observer: Arc<Observation>,
}

impl DirectExit {
    pub fn matches(&self, original: &ConsoleTerminal) -> bool {
        Arc::ptr_eq(&self.child, &original.child)
            && matches!(&original.exit, ConsoleExit::Direct(exit) if Arc::ptr_eq(&self.observer, exit))
    }

    pub fn confirmed(&self) -> bool {
        self.observer.delivered() && self.child.reaped()
    }
}

impl ConsoleTerminal {
    pub fn capture(pid: i32) -> Option<Self> {
        ConsolePty::capture(pid).map(|child| Self {
            child: Arc::new(child),
            exit: ConsoleExit::Legacy(Observation::new()),
        })
    }

    pub fn direct_exit(&self) -> Option<DirectExit> {
        let ConsoleExit::Direct(observer) = &self.exit else {
            return None;
        };
        Some(DirectExit {
            child: Arc::clone(&self.child),
            observer: Arc::clone(observer),
        })
    }

    pub fn current(&self) -> bool {
        self.child.current()
    }

    pub fn reaped(&self) -> bool {
        self.child.reaped()
    }

    pub fn observe_exit(&self) {
        if let ConsoleExit::Legacy(observation) = &self.exit {
            observation.acknowledge();
        }
    }

    pub fn exit_confirmed(&self) -> bool {
        self.observation().delivered() && self.reaped()
    }

    pub async fn stop<A: Admission>(
        &self,
        admit: &A,
        require_exit: bool,
    ) -> Result<bool, StopError<A::Error>> {
        let observed = require_exit.then(|| self.observation().confirm());
        let drain = match self.exit {
            ConsoleExit::Legacy(_) => Duration::ZERO,
            ConsoleExit::Direct(_) => reverie_host::terminal_pty::DIRECT_EXIT_DRAIN,
        };
        stop::stop_console_child(&self.child, admit, observed, drain).await
    }

    fn observation(&self) -> &Observation {
        match &self.exit {
            ConsoleExit::Legacy(observation) => observation,
            ConsoleExit::Direct(observation) => observation,
        }
    }
}

impl DirectTerminal {
    pub fn spawn(launch: DirectPtyLaunch) -> io::Result<Self> {
        DirectPty::spawn(launch).map(|pty| Self {
            pty,
            observation: Arc::new(Observation::new()),
        })
    }

    pub fn pid(&self) -> u32 {
        self.pty.pid()
    }

    pub fn stop_authority(&self) -> Option<ConsoleTerminal> {
        self.pty.stop_authority().map(|child| ConsoleTerminal {
            child,
            exit: ConsoleExit::Direct(Arc::clone(&self.observation)),
        })
    }

    pub async fn observe<E: TerminalEvents>(
        &self,
        events: &E,
        strip_form_feed: bool,
    ) -> Result<(), ObserveError<E::Error>> {
        if !self.observation.begin() {
            return Err(ObserveError::AlreadyObserved);
        }
        let output_error = output::forward_output(&self.pty, events, strip_form_feed).await;
        let exit_code = match self.pty.exit_code().await {
            Ok(code) => code,
            Err(error) => {
                self.observation.unconfirmed();
                return Err(ObserveError::Io(error));
            }
        };
        let event = TerminalExit {
            exit_code,
            output_error,
        };
        match events.exit(event, self.observation.publication()).await {
            Ok(()) if self.observation.delivered() => Ok(()),
            Ok(()) => Err(ObserveError::ExitUnconfirmed),
            Err(error) => {
                self.observation.unconfirmed();
                Err(ObserveError::Publication(error))
            }
        }
    }

    pub fn write(&self, bytes: Vec<u8>) -> io::Result<()> {
        self.pty.write(bytes)
    }

    pub fn resize(&self, size: TerminalSize) -> io::Result<()> {
        self.pty.resize(size)
    }
}
