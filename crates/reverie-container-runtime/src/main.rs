//! Docker-owned supervision for the website, local inference and GPU telemetry.
//! The container never invokes Nix, Docker, systemctl or a host executable. Only the website's
//! exit ends the container. The local model server (see `model`), the model relay, GPU telemetry
//! and private access are optional parts: each is started again with backoff while it fails, and
//! its state is published to the website (see `parts`).
mod config;
mod model;
mod parts;
mod tailscale;
mod worker_gpu;

use config::{Model, Result};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use parts::{Board, Liveness};
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;
use tokio::task::JoinHandle;

struct RuntimeDirectory(PathBuf);

impl RuntimeDirectory {
    fn new() -> Result<Self> {
        let mut random = [0_u8; 12];
        getrandom::getrandom(&mut random).map_err(|error| error.to_string())?;
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("reverie-container-{suffix}"));
        DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for RuntimeDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn program(variable: &str) -> Result<OsString> {
    std::env::var_os(variable).ok_or_else(|| format!("{variable} is missing from the image").into())
}

/// GPU telemetry that wrote nothing for this long is taken to hang and is started again. It
/// writes every 15 seconds, a reading or why there is none.
const TELEMETRY_STALE: Duration = Duration::from_secs(90);

fn telemetry_stale() -> Duration {
    std::env::var("REVERIE_GPU_TELEMETRY_STALE_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map_or(TELEMETRY_STALE, Duration::from_secs)
}

fn model_relay(socket: &Path, port: u16) -> Result<Command> {
    let mut relay = Command::new(program("REVERIE_MODEL_RELAY")?);
    relay
        .arg(program("REVERIE_MODEL_RELAY_SCRIPT")?)
        .env("REVERIE_MODEL_SOCKET", socket)
        .env("REVERIE_MODEL_PORT", port.to_string());
    Ok(relay)
}

fn telemetry(output: &Path) -> Result<Command> {
    let mut publisher = Command::new(program("REVERIE_GPU_PUBLISHER")?);
    publisher.arg("--output").arg(output);
    Ok(publisher)
}

pub(crate) async fn stop(child: &mut Child) {
    if let Some(id) = child.id().and_then(|id| i32::try_from(id).ok()) {
        let _ = kill(Pid::from_raw(id), Signal::SIGTERM);
    }
    if tokio::time::timeout(Duration::from_secs(25), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
    }
}

/// The optional parts and what stops them.
struct Parts {
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl Parts {
    /// Starts every optional part under supervision. None of them can fail this call.
    fn start(relay: Option<(PathBuf, u16)>, directory: &Path, board: &Arc<Board>) -> Self {
        let (stop, stopped) = watch::channel(false);
        let mut tasks = Vec::new();
        if let Some((socket, port)) = relay {
            tasks.push(parts::supervise(
                "relay",
                Arc::clone(board),
                stopped.clone(),
                move |reporter, stop| {
                    parts::child(model_relay(&socket, port), reporter, stop, None)
                },
            ));
        }
        let output = directory.join("gpu.json");
        let stale = telemetry_stale();
        tasks.push(parts::supervise(
            "telemetry",
            Arc::clone(board),
            stopped.clone(),
            move |reporter, stop| {
                let liveness: Liveness = parts::refreshes(output.clone(), stale);
                parts::child(telemetry(&output), reporter, stop, liveness)
            },
        ));
        if tailscale::enabled() {
            let directory = directory.to_path_buf();
            tasks.push(parts::supervise(
                "tailscale",
                Arc::clone(board),
                stopped,
                move |reporter, stop| tailscale::attempt(directory.clone(), reporter, stop),
            ));
        }
        Self { stop, tasks }
    }

    async fn stop(self) {
        let _ = self.stop.send(true);
        for task in self.tasks {
            let _ = task.await;
        }
    }
}

fn website(
    program: OsString,
    arguments: impl Iterator<Item = OsString>,
    directory: &Path,
    board: &Board,
    server: Option<&model::Service>,
) -> Result<Child> {
    let mut website = Command::new(program);
    website
        .args(arguments)
        .env("REVERIE_GPU_STATUS_FILE", directory.join("gpu.json"))
        .env("REVERIE_RUNTIME_STATUS_FILE", board.path())
        .env("REVERIE_MODEL_RELAY_MANAGED", "1")
        .kill_on_drop(true);
    if let Some(server) = server {
        website.env("REVERIE_MODEL_CONTROL_SOCKET", server.control());
    }
    Ok(website.spawn()?)
}

async fn run() -> Result<i32> {
    let mut arguments = std::env::args_os().skip(1);
    let web_program = arguments.next().ok_or("a website entrypoint is required")?;
    if web_program == "--worker-gpu-projection" {
        return worker_gpu::project(arguments);
    }
    if web_program == "--help" {
        println!(
            "reverie-container-runtime ENTRYPOINT [ARGS...]\nDocker supervises the website, optional local model and GPU telemetry. See docs/container-gpu.md."
        );
        return Ok(0);
    }
    let model = Model::from_env()?;
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    let directory = RuntimeDirectory::new()?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let board = Board::new(directory.0.join("runtime.json"));
    let relay = model
        .as_ref()
        .map(|model| (model.socket.clone(), model.port));
    let server = model
        .map(|model| model::start(model, &directory.0))
        .transpose()?;
    let parts = Parts::start(relay, &directory.0, &board);
    let mut website = website(
        web_program,
        arguments,
        &directory.0,
        &board,
        server.as_ref(),
    )?;
    let result = tokio::select! {
        result = website.wait() => result?.code().unwrap_or(1),
        _ = terminate.recv() => 0,
        _ = interrupt.recv() => 0,
    };
    let stop_server = async {
        if let Some(server) = server {
            server.stop().await;
        }
    };
    tokio::join!(stop(&mut website), stop_server, parts.stop());
    Ok(result)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(error) => {
            eprintln!("reverie-container-runtime: {error}");
            ExitCode::FAILURE
        }
    }
}
