//! The local model server, loaded only while the office asks for it or a request waits for it.
//!
//! The configured model socket is a front owned by this runtime from container start to stop. A
//! request that arrives there waits until the server answers its health check, for at most
//! [`front::HOLD_LIMIT`], and is then relayed byte for byte to the server's private socket. The
//! office sends `start`, `stop` and `status` over a control socket in the private runtime
//! directory. `stop` is refused while any request is open at the front; it closes the front to new
//! connections before it counts them, so a request that arrives while the server stops waits for
//! the next start instead of being cut. A server that exits on its own is restarted with backoff
//! while anyone still wants it, and never ends the container.
pub(crate) mod backoff;
mod control;
mod front;
mod supervisor;

use crate::config::{Model, Result};
use serde::Serialize;
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::UnixListener;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

/// What the server is doing, as the front and the office see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Phase {
    Stopped,
    Loading,
    Ready,
    Stopping,
    /// The server exited on its own and waits for its backoff before it is started again.
    Restarting,
}

/// State the front, the control socket and the supervisor share.
pub(crate) struct Shared {
    phase: watch::Sender<Phase>,
    /// Requests open at the front: waiting for the server or relayed to it.
    open: AtomicUsize,
    /// Requests open at the front that still wait for the server.
    held: AtomicUsize,
    /// Woken when a request starts waiting, so the supervisor can start the server.
    arrival: Notify,
}

impl Shared {
    fn new() -> Self {
        Self {
            phase: watch::Sender::new(Phase::Stopped),
            open: AtomicUsize::new(0),
            held: AtomicUsize::new(0),
            arrival: Notify::new(),
        }
    }

    fn open(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }

    fn held(&self) -> usize {
        self.held.load(Ordering::SeqCst)
    }

    /// Closes the front to new connections before a stop, and says whether the stop may go on.
    ///
    /// `Stopping` is published first and the open requests are counted after that. A request
    /// counts itself open before it reads the phase (`front::relay`), so one that this count
    /// misses reads `Stopping`: it does not connect to the server about to stop, and waits for
    /// the next start under its hold. One that the count sees may already be connected: then
    /// `previous` is published again and nothing is stopped.
    fn close(&self, previous: Phase) -> bool {
        self.phase.send_replace(Phase::Stopping);
        if self.open() == 0 {
            return true;
        }
        self.phase.send_replace(previous);
        false
    }
}

/// The running front, control socket and supervisor.
pub(crate) struct Service {
    control: PathBuf,
    shutdown: oneshot::Sender<()>,
    supervisor: JoinHandle<()>,
    listeners: [JoinHandle<()>; 2],
}

/// Prepares the key and the front socket and starts serving. The server itself is not started.
pub(crate) fn start(model: Model, directory: &Path) -> Result<Service> {
    reverie_local_model::private_key(&model.key).map_err(|error| error.to_string())?;
    DirBuilder::new().recursive(true).mode(0o700).create(
        model
            .socket
            .parent()
            .ok_or("model socket needs a parent directory")?,
    )?;
    reverie_local_model::prepare_socket(&model.socket).map_err(|error| error.to_string())?;
    let front = UnixListener::bind(&model.socket)?;
    let control = directory.join("model-control.sock");
    let commands = UnixListener::bind(&control)?;
    let upstream: Arc<Path> = directory.join("model.sock").into();
    let shared = Arc::new(Shared::new());
    let (requests, received) = mpsc::channel(16);
    let (shutdown, stopped) = oneshot::channel();
    let supervisor = supervisor::Supervisor::new(model, Arc::clone(&upstream), Arc::clone(&shared));
    Ok(Service {
        control,
        shutdown,
        supervisor: tokio::spawn(supervisor.run(received, stopped)),
        listeners: [
            tokio::spawn(front::serve(front, Arc::clone(&shared), upstream)),
            tokio::spawn(control::serve(commands, requests)),
        ],
    })
}

impl Service {
    /// The control socket the website is given.
    pub(crate) fn control(&self) -> &Path {
        &self.control
    }

    /// Stops the server gracefully, then the front and the control socket.
    pub(crate) async fn stop(self) {
        let _ = self.shutdown.send(());
        let _ = self.supervisor.await;
        for listener in self.listeners {
            listener.abort();
        }
    }
}

#[cfg(test)]
mod tests;
