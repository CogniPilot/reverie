//! The front's end of the terminal lanes (`reverie_contracts::terminal_lane_v1`).
//!
//! The console child reaches the Rust terminal owner
//! (`reverie_application::office_terminals`) on private sockets it inherits. `commands` serves
//! the asynchronous lane on descriptor 6: requests by id and the owner's event feed. `reads`
//! serves the synchronous lane on descriptor 7: one read at a time, on a thread of its own.
//!
//! A lane handler never waits on the console. It reads owner memory and makes bounded tmux
//! and process-table reads. A console that is blocked on the owner, or that has stopped
//! reading, holds only the lane's own writer.
//!
//! The sockets cannot be reopened, so a lane ends only when its descriptor does: when the
//! console closes it or exits. A frame the front cannot read is dropped. A place lost in the
//! stream is found again with the contract's ask and mark, and a lane whose task or thread
//! died is started again on the same socket, adrift, and asks.
use reverie_application::office_terminals::{
    OfficeSocket, OfficeTerminals,
    mux::{OfficeMux, SAVED_FILE},
};
use reverie_store::terminal_receipts::InputOwner;
use std::{io, path::Path, sync::Arc, time::Duration};

pub(crate) mod commands;
pub(crate) mod reads;

/// How long a lane that died waits before it is started again.
const RESTART_PAUSE: Duration = Duration::from_millis(100);

/// The lanes of one console child. Dropping them ends both.
pub(crate) struct Lanes {
    _commands: Option<commands::CommandLane>,
    _reads: Option<reads::ReadLane>,
}

impl Lanes {
    /// One owner of terminal state for the console's lanes and the routes the front answers,
    /// publishing into the state file the child inherited when it has one. With the Office
    /// data directory it also holds the mux registry saved there.
    pub(crate) fn start(
        child: &mut crate::process::FrontChild,
        data: Option<&Path>,
        input_owner: Option<Arc<InputOwner>>,
    ) -> io::Result<(OfficeTerminals, Self)> {
        let page = child.take_terminal_state();
        let terminals = match (data, page) {
            // The registry moves to this owner only together with the page the console reads it
            // from. A console without the page keeps its own registry and writes the file.
            (Some(root), Some(page)) => OfficeTerminals::owning(
                OfficeSocket::installed(),
                Some(page),
                &root.join(SAVED_FILE),
                OfficeMux::installed(),
            )?,
            (None, Some(page)) => OfficeTerminals::publishing(OfficeSocket::installed(), page),
            (_, None) => OfficeTerminals::installed(),
        };
        if let Some(owner) = input_owner
            && !terminals.install_input_owner(owner)
        {
            return Err(io::Error::other(
                "Office terminal input already has an owner",
            ));
        }
        let commands = child
            .take_terminal_commands()?
            .map(|socket| commands::CommandLane::start(socket, terminals.clone()));
        let reads = child
            .take_terminal_reads()
            .map(|socket| reads::ReadLane::start(socket, terminals.clone()))
            .transpose()?;
        Ok((
            terminals,
            Self {
                _commands: commands,
                _reads: reads,
            },
        ))
    }
}

/// How one run of a lane ended.
pub(crate) enum Run {
    /// Its descriptor is finished: the console closed it, or it failed. Nothing to restart.
    Ended(io::Result<()>),
    /// The task or thread serving it died. The socket is still open.
    Died,
}

fn report(lane: &str, what: &str) {
    let _ = reverie_diagnostics::stderr(
        format!("reverie-front: terminal {lane} lane {what}\n").as_bytes(),
    );
}

/// Whether a lane that ended this way is started again, adrift. Reports what happened.
fn restarts(lane: &str, run: Run) -> bool {
    match run {
        Run::Ended(Ok(())) => false,
        Run::Ended(Err(_)) => {
            report(lane, "failed");
            false
        }
        Run::Died => {
            report(lane, "died and is restarted");
            true
        }
    }
}
