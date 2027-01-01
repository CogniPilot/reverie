//! Bounded Office terminal observations, session setup and pane-checked geometry changes.
use crate::{
    command_capture::{self, Output, ReadError},
    tmux_client::{DEADLINE, command, valid_socket_name},
};
use reverie_contracts::tmux_panes::{FORMAT, LIVENESS_FORMAT};
use tokio::process::Command;

mod pane_capture;
mod pane_end;
mod pane_hooks;
mod pane_output;
mod pane_replay;
mod pane_resize;
pub mod process_stats;
mod session_effects;
mod session_setup;
mod shell;
mod viewer;
pub(crate) use pane_capture::{ExpectedPane, PANE_IDENTITY, matches_pane_state, read_identity};
pub use pane_capture::{
    PaneCaptures, PaneFrame, RegisteredPane, capture_text, registered_live_pane,
};
pub use pane_end::{PaneEnd, end_pane, process_tree, runs_inside, still_running};
pub use pane_end::{RegisteredEnd, end_registered_if};
pub use pane_hooks::{ProviderHookWitness, observe_provider_hooks};
pub use pane_output::PaneOutput;
pub use pane_replay::{RemotePaneHistory, ReplayMode};
pub use pane_resize::{IssuedResize, pane_dimensions, start_resize};
pub(crate) use session_effects::environment_arguments;
pub use session_effects::{SESSION_PANES_FORMAT, SessionEffect, apply, session_panes};
pub use session_setup::{CreatedSession, NewSession, TmuxSessionSetup};
pub use shell::{
    DeadShellPane, ShellCommand, ShellLaunch, ShellTarget, inspect_shell, published_shell,
};
pub use viewer::{
    CLIENT_FORMAT, active_pane_dead, active_pane_pid, clients, detach_client, local_session_exists,
    prepare_viewer_window, server_socket, startup_pane,
};

const LIMIT_BYTES: usize = 1024 * 1024;
const DIAGNOSTIC_BYTES: usize = 4096;

#[derive(Clone, Copy)]
enum Query {
    Snapshot,
    Reconcile,
    Liveness,
    ServerPid,
}

impl Query {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Snapshot | Self::Reconcile => &["list-panes", "-a", "-F", FORMAT],
            Self::Liveness => &["list-panes", "-a", "-F", LIVENESS_FORMAT],
            Self::ServerPid => &["display-message", "-p", "#{pid}"],
        }
    }
}

pub async fn snapshot(socket: &str) -> Option<String> {
    capture(socket, Query::Snapshot).await
}

/// A confirmed absent socket is an empty registry. An unreadable socket has no verdict.
pub async fn reconciliation_snapshot(socket: &str) -> Option<String> {
    capture(socket, Query::Reconcile).await
}

pub async fn liveness(socket: &str) -> Option<String> {
    capture(socket, Query::Liveness).await
}

pub async fn server_pid(socket: &str) -> Option<i32> {
    capture(socket, Query::ServerPid)
        .await?
        .trim()
        .parse::<i32>()
        .ok()
        .filter(|pid| *pid > 0)
}

pub async fn available() -> bool {
    let mut probe = Command::new("tmux");
    probe.arg("-V");
    run_command(probe, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES)
        .await
        .is_ok_and(|output| output.status.success())
}

pub(crate) async fn buffer_absent(socket: &str, name: &str) -> bool {
    run(
        socket,
        &["list-buffers", "-F", "#{buffer_name}"],
        LIMIT_BYTES,
        DIAGNOSTIC_BYTES,
    )
    .await
    .is_ok_and(|listed| {
        listed.status.success()
            && !listed
                .bytes
                .split(|byte| *byte == b'\n')
                .any(|line| line == name.as_bytes())
    })
}

/// Resolve the process-wide socket from the installed Office environment.
pub fn office_socket_name() -> String {
    if let Ok(socket) = std::env::var("REVERIE_TMUX_SOCKET")
        && valid_socket_name(&socket)
    {
        return socket;
    }
    match std::env::var("REVERIE_INSTANCE") {
        Ok(instance) if !instance.is_empty() => {
            let suffix = instance
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
                .take(32)
                .collect::<String>();
            format!("reverie-{suffix}")
        }
        _ => "reverie".into(),
    }
}

async fn capture(socket: &str, query: Query) -> Option<String> {
    let Output {
        status,
        bytes,
        diagnostic,
    } = run(socket, query.args(), LIMIT_BYTES, DIAGNOSTIC_BYTES)
        .await
        .ok()?;
    if status.success() {
        return if matches!(query, Query::Reconcile) {
            String::from_utf8(bytes).ok()
        } else {
            Some(String::from_utf8_lossy(&bytes).into_owned())
        };
    }
    (matches!(query, Query::Reconcile)
        && status.code() == Some(1)
        && bytes.is_empty()
        && absent_socket(&diagnostic, socket))
    .then(String::new)
}

async fn run(
    socket: &str,
    args: &[&str],
    limit: usize,
    diagnostic_limit: usize,
) -> Result<Output, ReadError> {
    let mut client = command(socket).ok_or(ReadError::Unavailable)?;
    client.args(args);
    run_command(client, limit, diagnostic_limit).await
}

async fn run_command(
    mut command: Command,
    limit: usize,
    diagnostic_limit: usize,
) -> Result<Output, ReadError> {
    command.env("LC_ALL", "C");
    command_capture::read(command, DEADLINE, limit, diagnostic_limit).await
}

pub(crate) fn absent_socket(diagnostic: &[u8], socket: &str) -> bool {
    std::str::from_utf8(diagnostic)
        .ok()
        .and_then(|message| message.strip_suffix('\n'))
        .and_then(|message| message.strip_prefix("error connecting to "))
        .and_then(|message| message.strip_suffix(" (No such file or directory)"))
        .is_some_and(|path| path.starts_with('/') && path.rsplit('/').next() == Some(socket))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use reverie_contracts::tmux_panes::{self, Liveness};
    use std::process::{Command, Stdio};

    pub(crate) struct Fixture(pub(crate) String);

    impl Fixture {
        pub(crate) fn new() -> Self {
            let mut nonce = [0; 8];
            getrandom::getrandom(&mut nonce).unwrap();
            Self(format!(
                "reverie-probe-test-{:016x}",
                u64::from_ne_bytes(nonce)
            ))
        }

        pub(crate) fn command(&self) -> Command {
            let mut command = Command::new("tmux");
            command.args(["-L", &self.0, "-f", "/dev/null"]);
            command.stdout(Stdio::null()).stderr(Stdio::null());
            command
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.command().arg("kill-server").status();
        }
    }

    #[tokio::test]
    async fn missing_socket_and_invalid_socket_stay_unknown() {
        let absent = Fixture::new();
        assert!(snapshot(&absent.0).await.is_none());
        if Command::new("tmux").arg("-V").output().is_ok() {
            assert_eq!(
                reconciliation_snapshot(&absent.0).await.as_deref(),
                Some("")
            );
        }
        assert!(reconciliation_snapshot("invalid socket").await.is_none());
        assert!(server_pid(&absent.0).await.is_none());
        assert!(liveness("untrusted socket / option").await.is_none());
    }

    #[test]
    fn only_the_exact_missing_socket_result_proves_absence() {
        let socket = "reverie-test";
        for refusal in [
            "error connecting to /tmp/tmux-1000/reverie-test (Permission denied)\n",
            "error connecting to /tmp/tmux-1000/reverie-test (Connection refused)\n",
            "error connecting to /tmp/tmux-1000/other (No such file or directory)\n",
            "error connecting to /tmp/tmux-1000/reverie-test (No such file or directory)\nextra\n",
        ] {
            assert!(!absent_socket(refusal.as_bytes(), socket));
        }
        assert!(absent_socket(
            b"error connecting to /tmp/tmux-1000/reverie-test (No such file or directory)\n",
            socket,
        ));
    }

    #[tokio::test]
    async fn observes_the_real_private_socket_when_tmux_is_installed() {
        if Command::new("tmux").arg("-V").output().is_err() {
            return;
        }
        let fixture = Fixture::new();
        assert!(
            fixture
                .command()
                .args(["new-session", "-d", "-s", "reverie-probe", "sleep", "15"])
                .status()
                .unwrap()
                .success()
        );
        let rows = tmux_panes::parse(&snapshot(&fixture.0).await.unwrap());
        assert_eq!(rows.len(), 1);
        let pid = rows[0].pid.unwrap();
        assert_ne!(server_pid(&fixture.0).await.unwrap(), pid);
        let report = liveness(&fixture.0).await.unwrap();
        assert_eq!(
            tmux_panes::liveness(Some(&report), "reverie-probe"),
            Liveness::Live(pid)
        );
    }
}
