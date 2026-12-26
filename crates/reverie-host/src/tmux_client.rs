//! Process custody shared by the Office's fixed tmux operations.
use crate::command_capture::terminate;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::{Instant, timeout_at},
};

pub(crate) const DEADLINE: Duration = Duration::from_secs(5);
pub(crate) const GUARD_REFUSAL: &[u8] = b"pane-changed\n";
const APPLIED: &[u8] = b"pane-applied\n";

pub(crate) fn valid_socket_name(socket: &str) -> bool {
    !socket.is_empty()
        && socket
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

pub(crate) fn command(socket: &str) -> Option<Command> {
    socket_client(socket, false)
}

/// Session creation is the operation allowed to start a server on the Office socket.
pub(crate) fn socket_command(socket: &str) -> Option<Command> {
    socket_client(socket, true)
}

fn socket_client(socket: &str, allow_start: bool) -> Option<Command> {
    if !valid_socket_name(socket) {
        return None;
    }
    let mut command = Command::new("tmux");
    if !allow_start {
        command.arg("-N");
    }
    command.args(["-L", socket]).kill_on_drop(true);
    Some(command)
}

/// The format is checked by tmux against the same target used to run the action.
pub(crate) fn guarded(
    socket: &str,
    target: &str,
    condition: &str,
    action: &str,
) -> Option<Command> {
    let mut command = command(socket)?;
    command.args(guarded_args(target, condition, action));
    Some(command)
}

pub(crate) fn guarded_args<'a>(
    target: &'a str,
    condition: &'a str,
    action: &'a str,
) -> [&'a str; 7] {
    [
        "if-shell",
        "-F",
        "-t",
        target,
        condition,
        action,
        "display-message -p pane-changed",
    ]
}

/// Quote literal words of a tmux command carried through a source-file parser.
pub(crate) fn quoted(args: &[impl AsRef<str>]) -> String {
    args.iter()
        .map(|arg| format!("'{}'", arg.as_ref().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn pane_digits(pane: &str) -> Option<&str> {
    let index = pane.strip_prefix('%').unwrap_or(pane);
    (!index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())).then_some(index)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectOutcome {
    Applied,
    Refused,
    Unconfirmed,
}

/// Owns the exact child that was started while the caller held admission.
pub struct IssuedCommand {
    child: Child,
    stdin: Option<String>,
    deadline: Instant,
}

impl IssuedCommand {
    pub async fn confirmed(self) -> bool {
        self.outcome().await == EffectOutcome::Applied
    }

    pub async fn outcome(mut self) -> EffectOutcome {
        let guarded = self.child.stdout.is_some();
        let result = timeout_at(self.deadline, async {
            if let Some(text) = self.stdin.take() {
                self.child
                    .stdin
                    .take()?
                    .write_all(text.as_bytes())
                    .await
                    .ok()?;
            }
            let mut output = Vec::new();
            if let Some(stdout) = self.child.stdout.take() {
                stdout
                    .take((GUARD_REFUSAL.len().max(APPLIED.len()) + 1) as u64)
                    .read_to_end(&mut output)
                    .await
                    .ok()?;
            }
            self.child.wait().await.ok().map(|status| (status, output))
        })
        .await;
        if let Ok(Some((status, output))) = result {
            return match (status.success(), guarded, output.as_slice()) {
                (true, false, b"") | (true, true, APPLIED) => EffectOutcome::Applied,
                (true, true, GUARD_REFUSAL) => EffectOutcome::Refused,
                _ => EffectOutcome::Unconfirmed,
            };
        }
        terminate(&mut self.child).await;
        EffectOutcome::Unconfirmed
    }
}

pub(crate) fn issue(
    mut command: Command,
    stdin: Option<String>,
    confirm_output: bool,
) -> Option<IssuedCommand> {
    let deadline = Instant::now() + DEADLINE;
    let child = command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if confirm_output {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    Some(IssuedCommand {
        child,
        stdin,
        deadline,
    })
}

pub(crate) fn escape_tmux_separator(mut text: String) -> String {
    // tmux interprets a trailing semicolon as a separator even in a single argv value.
    if text.ends_with(';') {
        text.insert(text.len() - 1, '\\');
    }
    text
}
