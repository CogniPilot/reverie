//! Installing-service child ownership. The service supplies its packaged Node
//! entrypoint and original argument vector; no wire request selects a command.
use command_fds::{CommandFdExt, FdMapping};
use reverie_contracts::terminal_lane_v1::{
    ASYNC_ENVIRONMENT as TERMINAL_COMMANDS, STATE_ENVIRONMENT as TERMINAL_STATE,
    SYNC_ENVIRONMENT as TERMINAL_READS,
};
use std::{
    ffi::OsString,
    io,
    net::Shutdown,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{process::Child, time::Instant};

pub struct InstalledChild {
    pub node: PathBuf,
    pub entrypoint: PathBuf,
    pub arguments: Vec<OsString>,
}
pub struct FrontChild {
    child: Child,
    channel: UnixStream,
    owner_sessions: Option<UnixStream>,
    #[cfg(target_os = "linux")]
    owner_mutations: Option<UnixStream>,
    #[cfg(target_os = "linux")]
    terminal_commands: Option<UnixStream>,
    #[cfg(target_os = "linux")]
    terminal_reads: Option<UnixStream>,
    #[cfg(target_os = "linux")]
    terminal_state: Option<std::fs::File>,
}
impl FrontChild {
    pub fn spawn(spec: InstalledChild, data: Option<&Path>) -> io::Result<Self> {
        let (channel, inherited) = UnixStream::pair()?;
        let (owner_sessions, session_peer) = UnixStream::pair()?;
        session_peer.set_read_timeout(Some(Duration::from_secs(2)))?;
        session_peer.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut command = tokio::process::Command::new(spec.node);
        command.arg(spec.entrypoint).args(spec.arguments);
        command
            .env("REVERIE_FRONT_CHILD", "1")
            .env("REVERIE_FRONT_OWNER_SESSIONS", "1")
            .env_remove("REVERIE_FRONT_OWNER_MUTATIONS")
            .env_remove(TERMINAL_COMMANDS)
            .env_remove(TERMINAL_READS)
            .env_remove(TERMINAL_STATE)
            .env_remove("REVERIE_FRONT_OWNER_IDENTITY");
        if let Some(root) = data {
            command.env("REVERIE_DATA_DIR", root);
            #[cfg(target_os = "linux")]
            command.env("REVERIE_FRONT_OWNER_IDENTITY", "1");
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        command.kill_on_drop(true);
        let mappings = vec![
            FdMapping {
                parent_fd: inherited.into(),
                child_fd: 3,
            },
            FdMapping {
                parent_fd: session_peer.into(),
                child_fd: 4,
            },
        ];
        #[cfg(target_os = "linux")]
        let (mappings, owner_mutations, terminal_commands, terminal_reads, terminal_state) =
            if data.is_some() {
                let (owner, peer) = UnixStream::pair()?;
                let (terminals, terminal_peer) = UnixStream::pair()?;
                // The console blocks on this lane. Its end carries the deadline, as the session
                // lane's does, so a read the owner has not answered returns to the console.
                let (reads, read_peer) = UnixStream::pair()?;
                read_peer.set_read_timeout(Some(Duration::from_secs(2)))?;
                read_peer.set_write_timeout(Some(Duration::from_secs(2)))?;
                // The state the owner publishes for the console to read in place. The console
                // inherits a read-only description of it.
                let (state, published) =
                    reverie_host::published_file::create(c"reverie-terminal-state")?;
                let mut mappings = mappings;
                mappings.push(FdMapping {
                    parent_fd: peer.into(),
                    child_fd: 5,
                });
                mappings.push(FdMapping {
                    parent_fd: terminal_peer.into(),
                    child_fd: reverie_contracts::terminal_lane_v1::ASYNC_FD,
                });
                mappings.push(FdMapping {
                    parent_fd: read_peer.into(),
                    child_fd: reverie_contracts::terminal_lane_v1::SYNC_FD,
                });
                mappings.push(FdMapping {
                    parent_fd: published,
                    child_fd: reverie_contracts::terminal_lane_v1::STATE_FD,
                });
                command.env("REVERIE_FRONT_OWNER_MUTATIONS", "1");
                command.env(TERMINAL_COMMANDS, "1");
                command.env(TERMINAL_READS, "1");
                command.env(TERMINAL_STATE, "1");
                (
                    mappings,
                    Some(owner),
                    Some(terminals),
                    Some(reads),
                    Some(state),
                )
            } else {
                (mappings, None, None, None, None)
            };
        command
            .as_std_mut()
            .fd_mappings(mappings)
            .map_err(io::Error::other)?;
        let child = command.spawn()?;
        // command-fds owns the child endpoint until Command is dropped. Keeping
        // it alive here would hide channel EOF after the actual child exits.
        drop(command);
        Ok(Self {
            child,
            channel,
            owner_sessions: Some(owner_sessions),
            #[cfg(target_os = "linux")]
            owner_mutations,
            #[cfg(target_os = "linux")]
            terminal_commands,
            #[cfg(target_os = "linux")]
            terminal_reads,
            #[cfg(target_os = "linux")]
            terminal_state,
        })
    }
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }
    pub fn channel(&self) -> io::Result<UnixStream> {
        self.channel.try_clone()
    }
    pub(crate) fn take_owner_sessions(&mut self) -> io::Result<tokio::net::UnixStream> {
        let socket = self
            .owner_sessions
            .take()
            .ok_or_else(|| io::Error::other("Owner session channel is already owned"))?;
        async_socket(socket)
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn take_owner_mutations(&mut self) -> io::Result<Option<tokio::net::UnixStream>> {
        self.owner_mutations.take().map(async_socket).transpose()
    }
    /// The asynchronous terminal lane, given to a child that has a data directory.
    #[cfg(target_os = "linux")]
    pub(crate) fn take_terminal_commands(&mut self) -> io::Result<Option<tokio::net::UnixStream>> {
        self.terminal_commands.take().map(async_socket).transpose()
    }
    /// The synchronous terminal lane, given to a child that has a data directory. It stays a
    /// blocking socket: the lane is served on a thread of its own.
    #[cfg(target_os = "linux")]
    pub(crate) fn take_terminal_reads(&mut self) -> Option<UnixStream> {
        self.terminal_reads.take()
    }
    /// The file the terminal owner publishes its state into, for a child that has a data
    /// directory. The child holds a read-only description of the same file.
    #[cfg(target_os = "linux")]
    pub(crate) fn take_terminal_state(&mut self) -> Option<std::fs::File> {
        self.terminal_state.take()
    }
    pub fn close_channel(&self) -> io::Result<()> {
        self.channel.shutdown(Shutdown::Both)
    }
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait().await
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    /// The protocol owner sends shutdown before calling this. Its deadline is
    /// the absolute time to initiate KILL, not a promise of bounded kernel reap
    /// latency. Repeated signals do not extend it. Ownership remains here until
    /// wait confirms exit; an I/O error never means confirmed cleanup.
    pub async fn reap_by(&mut self, deadline: Instant) -> io::Result<ExitStatus> {
        match tokio::time::timeout_at(deadline, self.child.wait()).await {
            Ok(result) => result,
            Err(_) => {
                self.child.kill().await?;
                self.child.wait().await
            }
        }
    }
}

fn async_socket(socket: UnixStream) -> io::Result<tokio::net::UnixStream> {
    socket.set_nonblocking(true)?;
    tokio::net::UnixStream::from_std(socket)
}
impl Drop for FrontChild {
    fn drop(&mut self) {
        // Fallback cleanup, never an acknowledgement of an orderly shutdown.
        // Child's kill_on_drop is the last resort; normal paths explicitly reap.
        let _ = self.channel.shutdown(Shutdown::Both);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Duration;
    fn spec(name: &str) -> InstalledChild {
        InstalledChild {
            node: std::env::var_os("REVERIE_TEST_NODE")
                .expect("explicit pinned Node")
                .into(),
            entrypoint: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
            arguments: Vec::new(),
        }
    }
    #[test]
    #[ignore = "requires explicit REVERIE_TEST_NODE; real fd3 and lane grandchild qualification"]
    fn dedicated_channel_is_directly_bound_and_absent_from_ordinary_grandchildren() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // Without a data directory the child has the stream channel and the session lane. With
        // one it also has the account lane (fd 5), the terminal lanes (fd 6 and fd 7) and the
        // terminal owner's published state (fd 8). The fixture
        // checks every lane it was given, and that it was given no other.
        runtime.block_on(qualify_descriptor(None));
        let data = std::env::temp_dir().join("reverie-front-lane-qualification");
        runtime.block_on(qualify_descriptor(Some(&data)));
    }
    async fn qualify_descriptor(data: Option<&Path>) {
        let mut child = FrontChild::spawn(spec("fd-child.mjs"), data).unwrap();
        assert_eq!(child.terminal_commands.is_some(), data.is_some());
        assert_eq!(child.terminal_reads.is_some(), data.is_some());
        assert_eq!(child.terminal_state.is_some(), data.is_some());
        let mut channel = child.channel().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let challenge = format!("owned-channel-{}", std::process::id());
        channel.write_all(challenge.as_bytes()).unwrap();
        channel.shutdown(Shutdown::Write).unwrap();
        let mut response = String::new();
        channel.read_to_string(&mut response).unwrap();
        assert_eq!(response, format!("qualified:{challenge}"));
        assert!(
            child
                .reap_by(Instant::now() + Duration::from_secs(5))
                .await
                .unwrap()
                .success()
        );
    }
    #[test]
    #[ignore = "requires explicit REVERIE_TEST_NODE; real EOF and forced reap qualification"]
    fn eof_is_not_hidden_by_parent_command_and_deadline_reaps_an_unresponsive_child() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(qualify_exit());
    }
    async fn qualify_exit() {
        let mut child = FrontChild::spawn(spec("exit-child.mjs"), None).unwrap();
        let mut channel = child.channel().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(channel.read(&mut [0]).unwrap(), 0);
        assert_eq!(child.wait().await.unwrap().code(), Some(17));
        let mut child = FrontChild::spawn(spec("wait-child.mjs"), None).unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        let result = child.reap_by(deadline).await.unwrap();
        assert!(!result.success());
        assert!(child.id().is_none());
    }
}
