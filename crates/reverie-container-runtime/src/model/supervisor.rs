//! The one owner of the llama.cpp server process.
use super::backoff::{Backoff, STABLE};
use super::{Phase, Shared};
use crate::config::{Model, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};

/// How often a loading server is asked whether it is ready.
const PROBE_INTERVAL: Duration = Duration::from_millis(500);
/// The longest one health check may take.
const PROBE_LIMIT: Duration = Duration::from_secs(2);
/// A server that has not answered its health check after this long is stopped and counts as
/// failed. Loading the configured model from local storage takes about a minute at most.
const LOAD_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    Start,
    Stop,
    Status,
}

impl Order {
    pub(super) fn parse(text: &[u8]) -> Option<Self> {
        match text {
            b"start" => Some(Self::Start),
            b"stop" => Some(Self::Stop),
            b"status" => Some(Self::Status),
            _ => None,
        }
    }
}

pub(super) struct Request {
    pub(super) order: Order,
    pub(super) reply: oneshot::Sender<Status>,
}

/// The answer to every control command.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    state: Phase,
    /// The office's last word: `start` makes this true, an accepted `stop` false.
    wanted: bool,
    /// Requests open at the front, waiting or relayed.
    connections: usize,
    /// Of those, the requests that still wait for the server.
    waiting: usize,
    /// Failures since the server last stayed up for ten minutes or was stopped on request.
    restarts: u32,
    /// When a server that exited on its own is started again (milliseconds since the epoch).
    next_start_at: Option<u64>,
    last_exit: Option<String>,
    /// When the state last changed (milliseconds since the epoch).
    since: u64,
    /// False only for a `stop` refused because requests are open.
    accepted: bool,
}

fn epoch_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |elapsed| {
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    })
}

pub(super) struct Supervisor {
    model: Model,
    upstream: Arc<Path>,
    shared: Arc<Shared>,
    child: Option<Child>,
    office_wants: bool,
    backoff: Backoff,
    restart_at: Option<Instant>,
    started_at: Option<Instant>,
    probed_at: Instant,
    ready_at: Option<Instant>,
    last_exit: Option<String>,
    since: SystemTime,
    /// How long the office's `start` stands without another command (see `super::Layout`).
    lapse: Option<Duration>,
    /// When the office last sent a command.
    heard_at: Instant,
}

async fn exited(child: &mut Option<Child>) -> std::io::Result<ExitStatus> {
    match child {
        Some(child) => child.wait().await,
        None => std::future::pending().await,
    }
}

async fn due(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// The server answers `GET /health` with 200 once the model is loaded, and 503 while it loads.
async fn healthy(socket: &Path) -> bool {
    let check = async {
        let mut stream = UnixStream::connect(socket).await.ok()?;
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .ok()?;
        let mut head = [0_u8; 12];
        stream.read_exact(&mut head).await.ok()?;
        Some(&head == b"HTTP/1.1 200")
    };
    timeout(PROBE_LIMIT, check).await.ok().flatten() == Some(true)
}

impl Supervisor {
    pub(super) fn new(
        model: Model,
        upstream: Arc<Path>,
        shared: Arc<Shared>,
        lapse: Option<Duration>,
    ) -> Self {
        Self {
            model,
            upstream,
            shared,
            child: None,
            office_wants: false,
            backoff: Backoff::default(),
            restart_at: None,
            started_at: None,
            probed_at: Instant::now(),
            ready_at: None,
            last_exit: None,
            since: SystemTime::now(),
            lapse,
            heard_at: Instant::now(),
        }
    }

    pub(super) async fn run(
        mut self,
        mut requests: mpsc::Receiver<Request>,
        mut shutdown: oneshot::Receiver<()>,
    ) {
        loop {
            self.reconcile();
            let (restart_at, probe_at, lapse_at) =
                (self.restart_at, self.probe_at(), self.lapse_at());
            tokio::select! {
                Some(request) = requests.recv() => self.answer(request).await,
                result = exited(&mut self.child) => self.exited(result),
                () = self.shared.arrival.notified() => {}
                () = due(restart_at) => self.restart_at = None,
                () = due(probe_at) => self.probe().await,
                () = due(lapse_at) => self.lapsed().await,
                _ = &mut shutdown => break,
            }
        }
        self.halt().await;
    }

    /// The office asked for the server, or a request is open at the front.
    fn wanted(&self) -> bool {
        self.office_wants || self.shared.open() > 0
    }

    /// When a loading server is next asked whether it is ready.
    fn probe_at(&self) -> Option<Instant> {
        (self.child.is_some() && self.ready_at.is_none()).then(|| self.probed_at + PROBE_INTERVAL)
    }

    fn phase(&self) -> Phase {
        match (&self.child, self.ready_at, self.restart_at) {
            (Some(_), Some(_), _) => Phase::Ready,
            (Some(_), None, _) => Phase::Loading,
            (None, _, Some(_)) if self.wanted() => Phase::Restarting,
            _ => Phase::Stopped,
        }
    }

    fn publish(&mut self, phase: Phase) {
        if self.shared.phase.send_replace(phase) != phase {
            self.since = SystemTime::now();
        }
    }

    /// Starts the server when it is wanted and not waiting for its backoff, then publishes.
    fn reconcile(&mut self) {
        if self.child.is_none() && self.restart_at.is_none() && self.wanted() {
            match self.spawn() {
                Ok(child) => {
                    self.child = Some(child);
                    self.started_at = Some(Instant::now());
                    self.probed_at = Instant::now();
                    self.ready_at = None;
                }
                Err(error) => self.failed(format!("could not start: {error}")),
            }
        }
        self.publish(self.phase());
    }

    fn spawn(&self) -> Result<Child> {
        // The private socket of a server that exited is left behind; it is never a live one here.
        reverie_local_model::prepare_socket(&self.upstream).map_err(|error| error.to_string())?;
        Ok(server_command(&self.model, &self.upstream)?.spawn()?)
    }

    fn exited(&mut self, result: std::io::Result<ExitStatus>) {
        self.child = None;
        self.failed(match result {
            Ok(status) => format!("exited: {status}"),
            Err(error) => format!("could not be waited for: {error}"),
        });
    }

    /// Records a failure and schedules the next start. Whether it happens is decided then.
    fn failed(&mut self, reason: String) {
        eprintln!("local inference {reason}");
        if self.ready_at.is_some_and(|at| at.elapsed() >= STABLE) {
            self.backoff.reset();
        }
        self.started_at = None;
        self.ready_at = None;
        self.last_exit = Some(reason);
        self.restart_at = Some(Instant::now() + self.backoff.next());
    }

    async fn probe(&mut self) {
        let healthy = healthy(&self.upstream).await;
        self.probed_at = Instant::now();
        if healthy {
            self.ready_at = Some(Instant::now());
            return;
        }
        if self.started_at.is_some_and(|at| at.elapsed() >= LOAD_LIMIT) {
            if let Some(mut child) = self.child.take() {
                crate::stop(&mut child).await;
            }
            self.failed("did not become ready within 15 minutes".into());
        }
    }

    async fn answer(&mut self, request: Request) {
        self.heard_at = Instant::now();
        let accepted = match request.order {
            Order::Start => {
                self.office_wants = true;
                self.reconcile();
                true
            }
            Order::Stop => self.stop_requested().await,
            Order::Status => true,
        };
        let _ = request.reply.send(self.status(accepted));
    }

    /// When the office's `start` lapses, while one stands in a model container.
    fn lapse_at(&self) -> Option<Instant> {
        self.lapse
            .filter(|_| self.office_wants)
            .map(|lapse| self.heard_at + lapse)
    }

    /// The office sent nothing for the whole lapse, so its `start` no longer stands: the server is
    /// stopped as on the office's own `stop`. An open request keeps it, and the lapse is counted
    /// again from now.
    async fn lapsed(&mut self) {
        eprintln!("local inference: the office sent no command for a while; its start lapses");
        if !self.stop_requested().await {
            self.heard_at = Instant::now();
        }
    }

    /// A `stop` while a request is open is refused: the office asks again later. A running server
    /// is closed to new connections before the requests are counted (`Shared::close`).
    async fn stop_requested(&mut self) -> bool {
        if self.shared.open() > 0 || (self.child.is_some() && !self.shared.close(self.phase())) {
            return false;
        }
        self.office_wants = false;
        self.halt().await;
        self.publish(self.phase());
        true
    }

    /// Stops the server gracefully and forgets any scheduled restart.
    async fn halt(&mut self) {
        if let Some(mut child) = self.child.take() {
            self.publish(Phase::Stopping);
            crate::stop(&mut child).await;
        }
        self.started_at = None;
        self.ready_at = None;
        self.restart_at = None;
        self.backoff.reset();
    }

    fn status(&self, accepted: bool) -> Status {
        let wall = SystemTime::now();
        let now = Instant::now();
        Status {
            state: self.phase(),
            wanted: self.office_wants,
            connections: self.shared.open(),
            waiting: self.shared.held(),
            restarts: self.backoff.failures(),
            next_start_at: self
                .restart_at
                .map(|at| epoch_ms(wall + at.saturating_duration_since(now))),
            last_exit: self.last_exit.clone(),
            since: epoch_ms(self.since),
            accepted,
        }
    }
}

/// The llama.cpp server for the configured model, listening on the private socket `upstream`.
pub(super) fn server_command(model: &Model, upstream: &Path) -> Result<Command> {
    let mut server = Command::new(crate::program("REVERIE_LLAMA_SERVER")?);
    server
        .arg("--model")
        .arg(&model.weights)
        .arg("--alias")
        .arg(&model.alias)
        .arg("--host")
        .arg(upstream)
        .arg("--port")
        .arg(model.port.to_string())
        .arg("--ctx-size")
        .arg(model.context.to_string())
        .args(["--parallel", "1", "--threads", "8", "--gpu-layers"])
        .arg(&model.layers)
        .args(["--flash-attn", "auto", "--cache-type-k"])
        .arg(model.cache_type())
        .arg("--cache-type-v")
        .arg(model.cache_type())
        .arg("--api-key-file")
        .arg(&model.key)
        .args(reverie_local_model::sampling_args(model.sampling_profile))
        .kill_on_drop(true);
    if let Some(projector) = &model.projector {
        server
            .arg("--mmproj")
            .arg(projector)
            .arg("--image-max-tokens")
            .arg(model.image_max_tokens.to_string());
    }
    if let Some(driver) = std::env::var_os("NVIDIA_CTK_LIBCUDA_DIR") {
        let mut paths = vec![PathBuf::from(driver)];
        if let Some(previous) = std::env::var_os("LD_LIBRARY_PATH") {
            paths.extend(std::env::split_paths(&previous));
        }
        server.env("LD_LIBRARY_PATH", std::env::join_paths(paths)?);
    }
    Ok(server)
}
