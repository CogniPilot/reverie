//! The host transport for one attach-only client of an existing Office tmux session.
use super::OwnedPty;
use crate::tmux_client::valid_socket_name;
use nix::poll::{PollFd, PollFlags, poll};
use reverie_contracts::terminal_lane_v1::MuxName;
use reverie_core::worker_launch::TerminalSize;
use std::{
    fs::File,
    io,
    os::fd::{AsFd, AsRawFd},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::Arc,
};
use tokio::process::{Child, Command};

/// The original attach process and its PTY. Effect admission and the lifetime
/// of the registered pane are the responsibility of the Office terminal owner.
pub struct AttachedTerminal {
    terminal: OwnedPty,
    client: Child,
    tty: PathBuf,
}

impl AttachedTerminal {
    /// Start the fixed attach command. The packaged setsid claims the new
    /// slave as the child's controlling terminal and execs tmux.
    pub fn attach(
        socket: &str,
        session: &MuxName,
        directory: &Path,
        size: TerminalSize,
        truecolor: bool,
    ) -> io::Result<Self> {
        if !valid_socket_name(socket) || !directory.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let terminal = OwnedPty::open_with_mode(size, false).map_err(io::Error::other)?;
        let tty = nix::unistd::ttyname(terminal.slave_fd()?)?;
        let command = attach_command(socket, session, directory, truecolor);
        let (terminal, client) = spawn_on_pty(terminal, command)?;
        Ok(Self {
            terminal,
            client,
            tty,
        })
    }

    /// Observed client identity for correlation with the Office's tmux census.
    pub fn pid(&self) -> Option<u32> {
        self.client.id()
    }

    pub fn tty(&self) -> &Path {
        &self.tty
    }

    /// Separate I/O and reaping so an Office actor can observe both concurrently.
    pub fn into_parts(self) -> (TerminalIo, AttachClient) {
        (TerminalIo::new(self.terminal), AttachClient(self.client))
    }
}

pub(super) fn spawn_on_pty(
    mut terminal: OwnedPty,
    mut command: Command,
) -> io::Result<(OwnedPty, Child)> {
    let slave = terminal.slave_fd()?;
    command
        .stdin(Stdio::from(File::from(slave.try_clone_to_owned()?)))
        .stdout(Stdio::from(File::from(slave.try_clone_to_owned()?)))
        .stderr(Stdio::from(File::from(slave.try_clone_to_owned()?)))
        .kill_on_drop(true);
    let child = command.spawn()?;
    terminal.close_slave().map_err(io::Error::other)?;
    Ok((terminal, child))
}

const TERM: &str = "xterm-256color";

/// xterm.js discards the top rows on CSI S. Ask the Office tmux server
/// to advance by ordinary lines on this terminal type instead. This also
/// applies when the Office reattaches to a server that survived an upgrade.
fn preserve_history(command: &mut Command, session: &MuxName) {
    let name = session.as_str();
    let entry = format!("{TERM}:indn@");
    // if-shell can evaluate with no target. Check the literal session name
    // before adding the entry, and match a whole item in the server array.
    let original = format!("#{{==:#{{session_name}},{name}}}");
    let present = format!("#{{m:* {entry} *, #{{terminal-overrides}} }}");
    command
        .args(["if-shell", "-F", "-t"])
        .arg(format!("={name}:"))
        .arg(format!("#{{&&:{original},#{{!=:{present},1}}}}"))
        .arg(format!("set-option -as terminal-overrides ,{entry}"))
        .arg(";");
}

fn attach_command(socket: &str, session: &MuxName, directory: &Path, truecolor: bool) -> Command {
    // A newly spawned child inherits its parent's process group, so its PID
    // differs from that group ID. setsid can exec in that exact child.
    // tmux's -N disallows starting a server, and '=' requires the exact name.
    let mut command = Command::new("setsid");
    command.args(["--ctty", "--", "tmux", "-N", "-L", socket]);
    preserve_history(&mut command, session);
    command
        .args(["attach-session", "-t"])
        .arg(format!("={}", session.as_str()))
        .current_dir(directory)
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("TERM", TERM)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("CLAUDECODE");
    if truecolor {
        command.env("COLORTERM", "truecolor");
    } else {
        command.env_remove("COLORTERM");
    }
    command
}

#[derive(Clone)]
pub struct TerminalIo(Arc<OwnedPty>);

impl TerminalIo {
    pub(super) fn new(pty: OwnedPty) -> Self {
        Self(Arc::new(pty))
    }

    /// A closed devpts slave reports EIO to its master. Drain data before
    /// treating the closure as EOF.
    pub async fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        match self
            .ready_io(PollFlags::POLLIN, |pty| pty.try_read(bytes))
            .await
        {
            Err(error) if error.raw_os_error() == Some(libc::EIO) => Ok(0),
            other => other,
        }
    }

    /// Each return value counts the bytes accepted by the kernel. The caller
    /// retains any unwritten suffix and controls its own input receipts.
    pub async fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        self.ready_io(PollFlags::POLLOUT, |pty| pty.try_write(bytes))
            .await
    }

    /// A nonblocking write that can be made under the current registration guard.
    pub fn try_write(&self, bytes: &[u8]) -> io::Result<usize> {
        self.0.try_write(bytes)
    }

    pub async fn wait_writable(&self) -> io::Result<()> {
        self.wait_ready(PollFlags::POLLOUT).await
    }

    pub fn resize(&self, size: TerminalSize) -> io::Result<TerminalSize> {
        self.0.resize(size)?;
        let actual = rustix::termios::tcgetwinsize(self.0.as_fd())?;
        TerminalSize::try_new(actual.ws_col, actual.ws_row).map_err(io::Error::other)
    }

    pub fn confirms_client(&self, pid: u32, tty: &Path) -> io::Result<()> {
        let master = u32::try_from(self.0.as_raw_fd()).map_err(io::Error::other)?;
        super::window::confirms_client(master, pid, tty)
    }

    async fn ready_io(
        &self,
        flags: PollFlags,
        mut operation: impl FnMut(&OwnedPty) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            match operation(&self.0) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait_ready(flags).await?;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }

    async fn wait_ready(&self, flags: PollFlags) -> io::Result<()> {
        let terminal = self.0.clone();
        // Cancellation leaves at most one short poll holding the descriptor.
        tokio::task::spawn_blocking(move || poll_terminal(&terminal, flags))
            .await
            .map_err(io::Error::other)?
    }
}

fn poll_terminal(terminal: &OwnedPty, flags: PollFlags) -> io::Result<()> {
    let mut descriptors = [PollFd::new(terminal.as_fd(), flags)];
    match poll(&mut descriptors, 100_u16) {
        Ok(_) | Err(nix::errno::Errno::EINTR) => Ok(()),
        Err(error) => Err(io::Error::from(error)),
    }
}

pub struct AttachClient(Child);

impl AttachClient {
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.0.wait().await
    }

    pub async fn end(&mut self) -> io::Result<()> {
        self.0.kill().await
    }
}

#[cfg(test)]
mod tests;
