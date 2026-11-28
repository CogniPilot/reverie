//! The local model server, loaded only while the office asks for it or a request waits for it.
//!
//! The server runs in the office container or, where the office container requests no GPU, in a
//! model container of its own that the office starts (docs/container-gpu.md); [`Layout`] says
//! which. Its front is a socket owned by this runtime from container start to stop. A request
//! that arrives there waits until the server answers its health check, for at most
//! [`front::HOLD_LIMIT`], and is then relayed byte for byte to the server's private socket. The
//! office sends `start`, `stop` and `status` over a control socket that no laptop reaches. `stop`
//! is refused while any request is open at the front; it closes the front to new connections before
//! it counts them, so a request that arrives while the server stops waits for the next start instead
//! of being cut. A server that exits on its own is restarted with backoff while anyone still wants
//! it, and never ends the container.
//!
//! In the office container of the second form, [`relay_to_container`] serves the configured
//! model socket and relays every request to the model container's front.
pub(crate) mod backoff;
mod control;
mod front;
mod relay;
mod supervisor;

use crate::config::{Front, Model, Result};
use serde::Serialize;
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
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
    shutdown: oneshot::Sender<()>,
    supervisor: JoinHandle<()>,
    listeners: [JoinHandle<()>; 2],
}

/// Where one model service listens.
pub(crate) struct Layout {
    /// Where requests arrive: the configured model socket in the office container, or the socket
    /// in the shared directory in a model container.
    pub(crate) front: PathBuf,
    /// The office's `start`, `stop` and `status`.
    pub(crate) control: PathBuf,
    /// The server's own socket, in a directory only this container reaches.
    pub(crate) upstream: PathBuf,
    /// How long the office's `start` stands without another command from it, in a model container
    /// that outlives an office which is stopped or gone. `None` in the office container.
    pub(crate) lapse: Option<Duration>,
}

/// In a model container, the office's last `start` lapses once it has sent nothing for this long.
/// It asks for the status every 10 seconds while it runs, so only an office that is stopped (for
/// an update, or for good) or hangs lets it lapse; the server is then unloaded once no request is
/// open, and loaded again by the next request or the next `start`.
const OFFICE_LAPSE: Duration = Duration::from_secs(15 * 60);

/// [`OFFICE_LAPSE`], or `REVERIE_MODEL_OFFICE_LAPSE_SECONDS`.
fn office_lapse() -> Duration {
    std::env::var("REVERIE_MODEL_OFFICE_LAPSE_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map_or(OFFICE_LAPSE, Duration::from_secs)
}

impl Layout {
    /// The server inside the office container, behind the configured model socket.
    pub(crate) fn office(model: &Model, directory: &Path) -> Self {
        Self {
            front: model.socket.clone(),
            control: Self::office_control(directory),
            upstream: directory.join("model.sock"),
            lapse: None,
        }
    }

    /// The control socket of a server in the office container, known before it is set up.
    pub(crate) fn office_control(directory: &Path) -> PathBuf {
        directory.join("model-control.sock")
    }

    /// The server in a model container. The office relays the model socket to `front` and sends
    /// its commands to `control`, both in the directory the two containers share.
    pub(crate) fn container(shared: &Path, directory: &Path) -> Self {
        Self {
            front: shared.join("model.sock"),
            control: shared.join("model-control.sock"),
            upstream: directory.join("model.sock"),
            lapse: Some(office_lapse()),
        }
    }
}

/// Makes the key when there is none yet, and the private directory of the model socket. Only the
/// office does this: a model container is given the office's key read-only.
pub(crate) fn prepare_office(key: &Path, socket: &Path) -> Result<()> {
    reverie_local_model::private_key(key).map_err(|error| error.to_string())?;
    DirBuilder::new().recursive(true).mode(0o700).create(
        socket
            .parent()
            .ok_or("model socket needs a parent directory")?,
    )?;
    Ok(())
}

fn listen(path: &Path) -> Result<UnixListener> {
    reverie_local_model::prepare_socket(path).map_err(|error| error.to_string())?;
    Ok(UnixListener::bind(path)?)
}

/// Binds the front and the control socket and starts serving. The server itself is not started.
pub(crate) fn start(model: Model, layout: Layout) -> Result<Service> {
    let front = listen(&layout.front)?;
    let commands = listen(&layout.control)?;
    let upstream: Arc<Path> = layout.upstream.into();
    let shared = Arc::new(Shared::new());
    let (requests, received) = mpsc::channel(16);
    let (shutdown, stopped) = oneshot::channel();
    let supervisor = supervisor::Supervisor::new(
        model,
        Arc::clone(&upstream),
        Arc::clone(&shared),
        layout.lapse,
    );
    Ok(Service {
        shutdown,
        supervisor: tokio::spawn(supervisor.run(received, stopped)),
        listeners: [
            tokio::spawn(front::serve(front, Arc::clone(&shared), upstream)),
            tokio::spawn(control::serve(commands, requests)),
        ],
    })
}

/// The office's model socket when the server runs in the model container: every request is
/// relayed to the model container's front in the shared directory, and waits here while that
/// container is not running (see [`relay::serve`]).
pub(crate) fn relay_to_container(front: &Front) -> Result<JoinHandle<()>> {
    prepare_office(&front.key, &front.socket)?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&front.shared)?;
    let listener = listen(&front.socket)?;
    Ok(tokio::spawn(relay::serve(
        listener,
        front.shared.join("model.sock").into(),
    )))
}

impl Service {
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
