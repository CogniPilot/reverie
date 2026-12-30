//! The Linux child and transport of one direct console terminal.
use super::{OwnedPty, TerminalIo, attachment::spawn_on_pty};
use crate::console_pty::ConsolePty;
use nix::sys::termios::{
    self, BaudRate, ControlFlags, InputFlags, LocalFlags, OutputFlags, SetArg,
    SpecialCharacterIndices as Character,
};
use reverie_core::worker_launch::TerminalSize;
use std::{env, ffi::OsString, io, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc};
use tokio::{
    process::{Child, Command},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::{Duration, Instant, timeout_at},
};

const WRITE_SLOTS: usize = 64;
const WRITE_BYTES: usize = 1024 * 1024;
/// A client waiting for the exit callback must allow the final reads to finish.
pub const DIRECT_EXIT_DRAIN: Duration = Duration::from_millis(200);

/// The already admitted direct launch recipe. It conveys no owner permission.
pub struct DirectPtyLaunch {
    pub binary: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
    pub size: TerminalSize,
}

#[derive(Clone, Copy)]
struct Exit {
    code: i32,
    at: Instant,
}

struct Write {
    bytes: Vec<u8>,
    _budget: OwnedSemaphorePermit,
}

/// Rust holds the original PTY descriptors, child and single ordered input queue.
pub struct DirectPty {
    pid: u32,
    stop: Option<Arc<ConsolePty>>,
    io: TerminalIo,
    input: mpsc::Sender<Write>,
    budget: Arc<Semaphore>,
    exit: watch::Receiver<Option<Exit>>,
    _owner: watch::Sender<()>,
}

impl DirectPty {
    pub fn spawn(launch: DirectPtyLaunch) -> io::Result<Self> {
        let runtime = tokio::runtime::Handle::try_current().map_err(io::Error::other)?;
        let terminal = OwnedPty::open_with_mode(launch.size, false).map_err(io::Error::other)?;
        configure_interactive(&terminal)?;
        let command = launch_command(launch)?;
        let (terminal, child) = spawn_on_pty(terminal, command)?;
        let pid = child.id().ok_or(io::ErrorKind::NotConnected)?;
        let stop = i32::try_from(pid)
            .ok()
            .and_then(ConsolePty::capture)
            .map(Arc::new);
        let io = TerminalIo::new(terminal);
        let (input, incoming) = mpsc::channel(WRITE_SLOTS);
        let (complete, exit) = watch::channel(None);
        let (owner, ownership) = watch::channel(());
        runtime.spawn(run_child(io.clone(), child, incoming, ownership, complete));
        Ok(Self {
            pid,
            stop,
            io,
            input,
            budget: Arc::new(Semaphore::new(WRITE_BYTES)),
            exit,
            _owner: owner,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn stop_authority(&self) -> Option<Arc<ConsolePty>> {
        self.stop.clone()
    }

    /// The caller retains the byte stream through the same post-exit drain
    /// interval as the old console transport, even if descendants keep the slave.
    pub async fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        let mut observed = self.exit.clone();
        let exited = *observed.borrow_and_update();
        let exited = match exited {
            Some(exit) => exit,
            None => tokio::select! {
                result = self.io.read(bytes) => return result,
                result = observed.changed() => {
                    result.map_err(io::Error::other)?;
                    observed.borrow().ok_or(io::ErrorKind::NotConnected)?
                }
            },
        };
        let deadline = exited.at + DIRECT_EXIT_DRAIN;
        if Instant::now() >= deadline {
            return Ok(0);
        }
        match timeout_at(deadline, self.io.read(bytes)).await {
            Ok(result) => result,
            Err(_) => Ok(0),
        }
    }

    pub fn write(&self, bytes: Vec<u8>) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
        let budget = self
            .budget
            .clone()
            .try_acquire_many_owned(size)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        self.input
            .try_send(Write {
                bytes,
                _budget: budget,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
                mpsc::error::TrySendError::Closed(_) => io::ErrorKind::NotConnected.into(),
            })
    }

    pub fn resize(&self, size: TerminalSize) -> io::Result<()> {
        self.io.resize(size).map(|_| ())
    }

    pub async fn exit_code(&self) -> io::Result<i32> {
        let mut exit = self.exit.clone();
        exit.wait_for(Option::is_some)
            .await
            .map(|exit| exit.expect("the observer matched a reaped child").code)
            .map_err(io::Error::other)
    }
}

async fn run_child(
    io: TerminalIo,
    mut child: Child,
    input: mpsc::Receiver<Write>,
    mut ownership: watch::Receiver<()>,
    complete: watch::Sender<Option<Exit>>,
) {
    let writer = async {
        let _ = write_input(&io, input).await;
        // The input side can close before the process ends. Still wait for
        // its actual exit or the original transport owner's departure.
        std::future::pending::<()>().await;
    };
    let result = tokio::select! {
        result = child.wait() => result,
        _ = ownership.changed() => {
            // The transport owner was dropped. End only the child this
            // task spawned and still owns, then reap it.
            let _ = child.start_kill();
            child.wait().await
        },
        () = writer => unreachable!("a closed input queue leaves the process supervised"),
    };
    if let Ok(status) = result {
        complete.send_replace(Some(Exit {
            code: status.code().unwrap_or(0),
            at: Instant::now(),
        }));
    }
}

async fn write_input(io: &TerminalIo, mut incoming: mpsc::Receiver<Write>) -> io::Result<()> {
    while let Some(packet) = incoming.recv().await {
        let mut pending = packet.bytes.as_slice();
        while !pending.is_empty() {
            let written = io.write(pending).await?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            pending = &pending[written..];
        }
    }
    Ok(())
}

fn launch_command(launch: DirectPtyLaunch) -> io::Result<Command> {
    let helper = env::var_os("PATH")
        .iter()
        .flat_map(env::split_paths)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join("setsid"))
        .find(|helper| {
            helper
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Office terminal helper unavailable",
            )
        })?;
    // Resolve the helper on the Office PATH, then use the admitted environment
    // for the program it will exec in the new controlling terminal.
    let mut command = Command::new(helper);
    command
        .args(["--ctty", "--"])
        .arg(launch.binary)
        .args(launch.args)
        .env_clear()
        .envs(launch.environment)
        .env("TERM", "xterm-256color")
        .env("PWD", &launch.cwd)
        .current_dir(launch.cwd);
    Ok(command)
}

fn configure_interactive(terminal: &OwnedPty) -> io::Result<()> {
    let slave = terminal.slave_fd()?;
    let mut attrs = termios::tcgetattr(slave)?;
    // Keep canonical keyboard editing, echo and UTF-8 erasure for direct shells.
    attrs.input_flags = InputFlags::ICRNL
        | InputFlags::IXON
        | InputFlags::IXANY
        | InputFlags::IMAXBEL
        | InputFlags::BRKINT
        | InputFlags::IUTF8;
    attrs.output_flags = OutputFlags::OPOST | OutputFlags::ONLCR;
    attrs.control_flags = ControlFlags::CREAD | ControlFlags::CS8 | ControlFlags::HUPCL;
    attrs.local_flags = LocalFlags::ICANON
        | LocalFlags::ISIG
        | LocalFlags::IEXTEN
        | LocalFlags::ECHO
        | LocalFlags::ECHOE
        | LocalFlags::ECHOK
        | LocalFlags::ECHOKE
        | LocalFlags::ECHOCTL;
    attrs.control_chars.fill(0);
    for (key, value) in [
        (Character::VEOF, 4),
        (Character::VEOL, u8::MAX),
        (Character::VEOL2, u8::MAX),
        (Character::VERASE, 0x7f),
        (Character::VWERASE, 23),
        (Character::VKILL, 21),
        (Character::VREPRINT, 18),
        (Character::VINTR, 3),
        (Character::VQUIT, 28),
        (Character::VSUSP, 26),
        (Character::VSTART, 17),
        (Character::VSTOP, 19),
        (Character::VLNEXT, 22),
        (Character::VDISCARD, 15),
        (Character::VMIN, 1),
    ] {
        attrs.control_chars[key as usize] = value;
    }
    termios::cfsetspeed(&mut attrs, BaudRate::B38400)?;
    termios::tcsetattr(slave, SetArg::TCSANOW, &attrs)?;
    Ok(())
}

#[cfg(test)]
mod tests;
