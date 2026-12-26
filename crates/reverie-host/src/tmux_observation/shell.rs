//! Local shell creation and dead-only replacement on the Office tmux socket.
use super::{
    DIAGNOSTIC_BYTES, RegisteredPane, TmuxSessionSetup,
    pane_capture::{ExpectedPane, PANE_IDENTITY, matches_pane_state, read_identity},
    reconciliation_snapshot, registered_live_pane, run,
    session_setup::session_args,
};
use crate::{
    local_shell::Program,
    tmux_client::{IssuedCommand, escape_tmux_separator, guarded, issue, socket_command},
};
use reverie_contracts::{
    provider_launch::shell::Mark, tmux_panes::reconciliation_rows, tmux_source,
};
use reverie_core::terminal_reconcile::local_name_fragment;
use std::{num::NonZeroU64, path::Path};
use tokio::process::Command;

#[derive(PartialEq)]
pub enum ShellTarget {
    Missing,
    Running(RegisteredPane),
    Dead(DeadShellPane),
}

#[derive(PartialEq)]
pub struct DeadShellPane {
    name: String,
    stamp: String,
}

impl ShellTarget {
    pub fn matches_started(&self, pane: &RegisteredPane) -> bool {
        match self {
            Self::Missing => true,
            Self::Dead(dead) => dead
                .stamp
                .as_bytes()
                .split(|byte| *byte == b' ')
                .take(4)
                .eq(pane.identity().split(|byte| *byte == b' ').take(4)),
            Self::Running(_) => false,
        }
    }
}

/// Missing and dead are positive observations from a complete exact census.
pub async fn inspect_shell(socket: &str, name: &str, expected: Option<i32>) -> Option<ShellTarget> {
    let Some((pid, dead)) = observed(socket, name).await? else {
        return Some(ShellTarget::Missing);
    };
    if expected != Some(pid) {
        return None;
    }
    if !dead {
        return registered_live_pane(socket, name, pid)
            .await
            .map(ShellTarget::Running);
    }
    let stamp = read_identity(socket, &format!("={name}:")).await?;
    matches_pane_state(&ExpectedPane { name, pid }, &stamp, "1").then_some(())?;
    Some(ShellTarget::Dead(DeadShellPane {
        name: name.into(),
        stamp: String::from_utf8(stamp).ok()?,
    }))
}

pub async fn published_shell(socket: &str, name: &str) -> Option<(i32, RegisteredPane, Mark)> {
    let (pid, false) = observed(socket, name).await?? else {
        return None;
    };
    let pane = registered_live_pane(socket, name, pid).await?;
    let target = format!("={name}:");
    let format = format!("{PANE_IDENTITY}|#{{pane_start_command}}");
    let args = ["display-message", "-p", "-t", &target, &format];
    let output = run(socket, &args, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES)
        .await
        .ok()?;
    let (identity, command) = std::str::from_utf8(&output.bytes).ok()?.split_once('|')?;
    if !output.status.success() || identity.as_bytes() != pane.identity() {
        return None;
    }
    let args = command.strip_prefix("env ")?;
    let (tag, _) = args.strip_prefix(MARKER)?.split_once(' ')?;
    Some((pid, pane, Mark::parse(tag)?))
}

async fn observed(socket: &str, name: &str) -> Option<Option<(i32, bool)>> {
    local_name_fragment(name)?;
    let report = reconciliation_snapshot(socket).await?;
    let mut matches = reconciliation_rows(&report)?
        .into_iter()
        .filter(|pane| pane.session_name == name);
    let Some(row) = matches.next() else {
        return Some(None);
    };
    (matches.next().is_none()).then_some(Some((row.pid?, row.dead?)))
}

pub struct ShellCommand {
    command: Command,
    guarded: bool,
}

pub struct ShellLaunch<'a> {
    pub socket: &'a str,
    pub name: &'a str,
    pub session: &'a str,
    pub workspace: &'a str,
    pub history: NonZeroU64,
    pub mark: &'a Mark,
}

impl ShellCommand {
    /// Write the launch attempt into tmux's recorded pane command.
    pub async fn prepare(
        setup: &TmuxSessionSetup,
        launch: ShellLaunch<'_>,
        program: &Program,
        target: &ShellTarget,
    ) -> Option<Self> {
        let ShellLaunch {
            socket,
            name,
            session,
            workspace,
            history,
            mark,
        } = launch;
        local_name_fragment(name)?;
        if !Path::new(workspace).is_absolute() || workspace.contains(['\0', '\r', '\n', '#']) {
            return None;
        }
        let mut tail = vec![
            "-e".into(),
            format!("REVERIE_SESSION_ID={session}"),
            "-e".into(),
            "REVERIE_MUX=1".into(),
            "env".into(),
            format!("{MARKER}{}", mark.tag()),
        ];
        // Multiple command arguments make tmux exec the literal program and arguments.
        tail.extend(program.argv().iter().cloned());
        let (command, guarded) = match target {
            ShellTarget::Missing => (
                Self::create(setup, socket, name, workspace, history, tail).await?,
                false,
            ),
            ShellTarget::Dead(dead) if dead.name == name => {
                (Self::respawn(socket, dead, workspace, tail)?, true)
            }
            _ => return None,
        };
        Some(Self { command, guarded })
    }

    async fn create(
        setup: &TmuxSessionSetup,
        socket: &str,
        name: &str,
        workspace: &str,
        history: NonZeroU64,
        tail: Vec<String>,
    ) -> Option<Command> {
        let live = setup.live_history(socket).await;
        let mut command = socket_command(socket)?;
        let workspace = escape_tmux_separator(workspace.to_owned());
        let tail: Vec<_> = tail.into_iter().map(escape_tmux_separator).collect();
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(session_args(name, history, live, &workspace, &tail, None));
        Some(command)
    }

    fn respawn(
        socket: &str,
        dead: &DeadShellPane,
        workspace: &str,
        tail: Vec<String>,
    ) -> Option<Command> {
        let target = format!("={}:", dead.name);
        let mut args = vec![
            "respawn-pane".into(),
            "-c".into(),
            workspace.into(),
            "-t".into(),
            target.clone(),
        ];
        args.extend(tail);
        let encoded = tmux_source::encode(&[args]).ok()?;
        let action = format!(
            "{} ; display-message -p pane-applied",
            encoded.strip_suffix('\n')?
        );
        let check = format!("#{{==:{PANE_IDENTITY},{}}}", dead.stamp);
        guarded(socket, &target, &check, &action)
    }

    pub fn start(self) -> Option<IssuedCommand> {
        issue(self.command, None, self.guarded)
    }
}

const MARKER: &str = "REVERIE_SHELL_LAUNCH=";
