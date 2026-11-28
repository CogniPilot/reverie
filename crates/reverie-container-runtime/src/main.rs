//! Docker-owned supervision for the website, local inference and GPU telemetry.
//! The container never invokes Nix, Docker, systemctl or a host executable. Only the website's
//! exit ends the office container. The local model server (see `model`), the model relay, GPU
//! telemetry and private access are optional parts: each is started again with backoff while it
//! fails, and its state is published to the website (see `parts`).
//!
//! Where the office container requests no GPU, the local model server and GPU telemetry run in a
//! model container of their own, started by the office with `--model-only` (see
//! [`model_container`]); the office then relays its model socket there.
mod config;
mod model;
mod parts;
mod tailscale;
mod worker_gpu;

use config::{Front, Model, Result};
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
/// The argument that makes this runtime a model container (see [`model_container`]).
const MODEL_ONLY: &str = "--model-only";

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

/// Which optional parts run, and where.
#[derive(Default)]
struct Selection {
    /// The loopback model relay: the model socket and its port.
    relay: Option<(PathBuf, u16)>,
    /// GPU telemetry and the file it writes.
    telemetry: Option<PathBuf>,
    /// Private access, with the directory of its state.
    tailscale: Option<PathBuf>,
}

/// The optional parts and what stops them.
struct Parts {
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl Parts {
    /// Starts every selected part under supervision. None of them can fail this call.
    fn start(selection: Selection, board: &Arc<Board>) -> Self {
        let (stop, stopped) = watch::channel(false);
        let mut tasks = Vec::new();
        if let Some((socket, port)) = selection.relay {
            tasks.push(parts::supervise(
                "relay",
                Arc::clone(board),
                stopped.clone(),
                move |reporter, stop| {
                    parts::child(model_relay(&socket, port), reporter, stop, None)
                },
            ));
        }
        if let Some(output) = selection.telemetry {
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
        }
        if let Some(directory) = selection.tailscale {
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

/// Where the office's local model server runs, if it has one. Both forms keep the model socket
/// and its loopback relay port (`endpoint`) in the office.
enum Local {
    None,
    /// In this container.
    Here {
        server: model::Service,
        endpoint: (PathBuf, u16),
    },
    /// In the model container. This relays the model socket to it through the shared directory.
    Container {
        relay: JoinHandle<()>,
        shared: PathBuf,
        endpoint: (PathBuf, u16),
    },
}

impl Local {
    fn start(directory: &Path) -> Result<Self> {
        if let Some(front) = Front::from_env()? {
            return Ok(Self::Container {
                relay: model::relay_to_container(&front)?,
                endpoint: (front.socket, front.port),
                shared: front.shared,
            });
        }
        let Some(model) = Model::from_env()? else {
            return Ok(Self::None);
        };
        model::prepare_office(&model.key, &model.socket)?;
        let layout = model::Layout::office(&model, directory);
        let endpoint = (model.socket.clone(), model.port);
        Ok(Self::Here {
            server: model::start(model, layout)?,
            endpoint,
        })
    }

    /// The parts of the office container. GPU telemetry runs where the GPU is.
    fn selection(&self, directory: &Path) -> Selection {
        let relay = match self {
            Self::None => None,
            Self::Here { endpoint, .. } | Self::Container { endpoint, .. } => {
                Some(endpoint.clone())
            }
        };
        Selection {
            relay,
            telemetry: (!matches!(self, Self::Container { .. }))
                .then(|| directory.join("gpu.json")),
            tailscale: tailscale::enabled().then(|| directory.to_path_buf()),
        }
    }

    /// What the website is told of the model server and the GPU.
    fn environment(&self, website: &mut Command, directory: &Path) {
        match self {
            Self::None => {
                website.env("REVERIE_GPU_STATUS_FILE", directory.join("gpu.json"));
            }
            Self::Here { server, .. } => {
                website
                    .env("REVERIE_GPU_STATUS_FILE", directory.join("gpu.json"))
                    .env("REVERIE_MODEL_CONTROL_SOCKET", server.control());
            }
            Self::Container { shared, .. } => {
                website
                    .env("REVERIE_GPU_STATUS_FILE", shared.join("gpu.json"))
                    .env(
                        "REVERIE_MODEL_RUNTIME_STATUS_FILE",
                        shared.join("runtime.json"),
                    )
                    .env(
                        "REVERIE_MODEL_CONTROL_SOCKET",
                        shared.join("model-control.sock"),
                    )
                    .env(config::SHARED_DIRECTORY, shared);
            }
        }
    }

    async fn stop(self) {
        match self {
            Self::None => {}
            Self::Here { server, .. } => server.stop().await,
            Self::Container { relay, .. } => relay.abort(),
        }
    }
}

fn website(
    program: OsString,
    arguments: impl Iterator<Item = OsString>,
    directory: &Path,
    board: &Board,
    local: &Local,
) -> Result<Child> {
    let mut website = Command::new(program);
    website
        .args(arguments)
        .env("REVERIE_RUNTIME_STATUS_FILE", board.path())
        .env("REVERIE_MODEL_RELAY_MANAGED", "1")
        .kill_on_drop(true);
    local.environment(&mut website, directory);
    Ok(website.spawn()?)
}

async fn stopped(
    terminate: &mut tokio::signal::unix::Signal,
    interrupt: &mut tokio::signal::unix::Signal,
) {
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
}

/// The office container: the website, its local model or the relay to the model container, and
/// the optional parts. Only the website's exit ends it.
async fn office(web_program: OsString, arguments: impl Iterator<Item = OsString>) -> Result<i32> {
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    let directory = RuntimeDirectory::new()?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let board = Board::new(directory.0.join("runtime.json"));
    let local = Local::start(&directory.0)?;
    let parts = Parts::start(local.selection(&directory.0), &board);
    let mut website = website(web_program, arguments, &directory.0, &board, &local)?;
    let result = tokio::select! {
        result = website.wait() => result?.code().unwrap_or(1),
        () = stopped(&mut terminate, &mut interrupt) => 0,
    };
    tokio::join!(stop(&mut website), local.stop(), parts.stop());
    Ok(result)
}

/// A model container: the local model server behind the shared directory, and GPU telemetry.
/// It runs until it is stopped; neither the server nor telemetry can end it. Its office starts
/// and supervises it (docs/container-gpu.md).
async fn model_container() -> Result<i32> {
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    let model = Model::from_env()?.ok_or("a model container needs REVERIE_LOCAL_MODEL")?;
    let shared = config::shared_directory()?;
    // The office's key, given read-only. The server reads it; this never writes one.
    if !fs::metadata(&model.key)?.is_file() {
        return Err("the model API key must be an existing regular file".into());
    }
    let directory = RuntimeDirectory::new()?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let board = Board::new(shared.join("runtime.json"));
    let server = model::start(model, model::Layout::container(&shared, &directory.0))?;
    let parts = Parts::start(
        Selection {
            telemetry: Some(shared.join("gpu.json")),
            ..Selection::default()
        },
        &board,
    );
    stopped(&mut terminate, &mut interrupt).await;
    tokio::join!(server.stop(), parts.stop());
    Ok(0)
}

async fn run() -> Result<i32> {
    let mut arguments = std::env::args_os().skip(1);
    let web_program = arguments.next().ok_or("a website entrypoint is required")?;
    if web_program == "--worker-gpu-projection" {
        return worker_gpu::project(arguments);
    }
    if web_program == MODEL_ONLY {
        return model_container().await;
    }
    if web_program == "--help" {
        println!(
            "reverie-container-runtime ENTRYPOINT [ARGS...]\nreverie-container-runtime {MODEL_ONLY}\nDocker supervises the website, optional local model and GPU telemetry, or in a model container the local model and GPU telemetry alone. See docs/container-gpu.md."
        );
        return Ok(0);
    }
    office(web_program, arguments).await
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
