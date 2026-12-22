//! Private tmux transport for one sign-in. Capture and input use its exact pane.
use super::{Failure, LIMIT, TIMEOUT, provider_environment};
use crate::{
    command_capture::{Capture, Output, read},
    tmux_client::{command, escape_tmux_separator, pane_digits, socket_command},
    tmux_observation::absent_socket,
};
use reverie_contracts::plan_install_receipt::Provider;
use reverie_core::ids::NativeOperationId;
use std::{
    ffi::{OsStr, OsString},
    io::ErrorKind,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    process::Command,
    task::spawn_blocking,
    time::{sleep, timeout},
};

const NAME: &str = "login";
const TARGET: &str = "=login:";
const BUFFER: &str = "reverie-login-code";
const DIAGNOSTIC_LIMIT: usize = 4096;

pub(super) struct Pane {
    socket: String,
    path: OsString,
    id: String,
}

pub(super) fn login_id() -> Result<String, Failure> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(|_| Failure::Unavailable)?;
    Ok(NativeOperationId::from_random_bytes(bytes)
        .as_str()
        .to_owned())
}

impl Pane {
    /// On uncertain start, close only the server named for this operation.
    pub(super) async fn start(
        id: &str,
        path: &OsStr,
        binary: &Path,
        provider: Provider,
        directory: &Path,
    ) -> Result<Self, (Failure, bool)> {
        let socket = format!("reverie-login-{id}");
        let mut client = socket_command(&socket).ok_or((Failure::Unavailable, true))?;
        provider_environment(&mut client, path);
        client.args([
            "-f",
            "/dev/null",
            "start-server",
            ";",
            "set-window-option",
            "-g",
            "remain-on-exit",
            "on",
            ";",
            "new-session",
            "-d",
            "-s",
            NAME,
            "-x",
            "400",
            "-y",
            "50",
            "-P",
            "-F",
            "#{pane_id}",
            "--",
            "env",
        ]);
        let args = provider_arguments(path, binary, provider, directory)
            .ok_or((Failure::Unavailable, true))?;
        client.args(args);
        let mut pane = Self {
            socket,
            path: path.to_owned(),
            id: String::new(),
        };
        if let Some(id) = pane_id(
            read(client, TIMEOUT, DIAGNOSTIC_LIMIT, DIAGNOSTIC_LIMIT)
                .await
                .ok(),
        ) {
            pane.id = id;
            return Ok(pane);
        }
        let closed = pane.close().await.is_ok();
        Err((Failure::PaneUnavailable, closed))
    }

    pub(super) async fn observe(&self) -> Result<(String, Option<u32>), Failure> {
        let mut client = self.client()?;
        client.args(["capture-pane", "-p", "-J", "-S", "-150", "-t", TARGET]);
        let output = checked(client).await?;
        let state = self.state().await?;
        let exit_code = match state {
            State::Running => None,
            State::Exited(code) => Some(code),
        };
        Ok((
            String::from_utf8_lossy(&output.bytes).into_owned(),
            exit_code,
        ))
    }

    pub(super) async fn submit(&self, code: &str) -> Result<(), Failure> {
        if self.state().await? != State::Running {
            return Err(Failure::Completed);
        }
        let mut client = self.client()?;
        client.args([
            "load-buffer",
            "-b",
            BUFFER,
            "-",
            ";",
            "paste-buffer",
            "-d",
            "-b",
            BUFFER,
            "-t",
            TARGET,
            ";",
            "send-keys",
            "-t",
            TARGET,
            "Enter",
        ]);
        // The code travels through stdin. It is never a process argument.
        let output = Capture::start(
            client,
            Some(code.to_owned()),
            TIMEOUT,
            [DIAGNOSTIC_LIMIT; 2],
        )
        .map_err(|_| Failure::PaneUnavailable)?
        .output()
        .await
        .map_err(|_| Failure::PaneUnavailable)?;
        output
            .status
            .success()
            .then_some(())
            .ok_or(Failure::PaneUnavailable)
    }

    pub(super) async fn close(&self) -> Result<(), Failure> {
        let mut client = self.client()?;
        client.arg("kill-server");
        let killed = read(client, TIMEOUT, DIAGNOSTIC_LIMIT, DIAGNOSTIC_LIMIT).await;
        if let Ok(output) = killed
            && socket_gone(&output, &self.socket).await
        {
            return Ok(());
        }
        // The tmux client can finish before the server stops listening.
        timeout(Duration::from_secs(2), self.confirm_close())
            .await
            .map_err(|_| Failure::PaneUnavailable)?
    }

    async fn confirm_close(&self) -> Result<(), Failure> {
        loop {
            let mut client = self.client()?;
            client.args(["list-sessions", "-F", "#{session_id}"]);
            let observed = read(client, TIMEOUT, DIAGNOSTIC_LIMIT, DIAGNOSTIC_LIMIT).await;
            if let Ok(output) = observed
                && socket_gone(&output, &self.socket).await
            {
                return Ok(());
            }
            sleep(Duration::from_millis(25)).await;
        }
    }

    fn client(&self) -> Result<Command, Failure> {
        let mut client = command(&self.socket).ok_or(Failure::PaneUnavailable)?;
        client
            .env("PATH", &self.path)
            .env("LC_ALL", "C")
            .env_remove("TMUX");
        Ok(client)
    }

    async fn state(&self) -> Result<State, Failure> {
        let mut client = self.client()?;
        client.args([
            "display-message",
            "-p",
            "-t",
            TARGET,
            "#{pane_id} #{pane_dead} #{pane_dead_status}",
        ]);
        let output = checked(client).await?;
        state(&self.id, &output.bytes).ok_or(Failure::PaneUnavailable)
    }
}

async fn socket_gone(output: &Output, socket: &str) -> bool {
    if output.status.code() != Some(1) || !output.bytes.is_empty() {
        return false;
    }
    if absent_socket(&output.diagnostic, socket) {
        return true;
    }
    let Some(path) = stopped_socket_path(&output.diagnostic, socket) else {
        return false;
    };
    // A dedicated login socket can retain its filesystem entry after exit.
    spawn_blocking(move || {
        UnixStream::connect(path).is_err_and(|error| {
            matches!(
                error.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::NotFound
            )
        })
    })
    .await
    .unwrap_or(false)
}

fn stopped_socket_path(diagnostic: &[u8], socket: &str) -> Option<PathBuf> {
    let line = std::str::from_utf8(diagnostic).ok()?.strip_suffix('\n')?;
    let path = line.strip_prefix("no server running on ")?;
    let path = Path::new(path);
    (path.is_absolute() && path.file_name() == Some(OsStr::new(socket))).then(|| path.to_owned())
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Running,
    Exited(u32),
}

fn state(expected: &str, output: &[u8]) -> Option<State> {
    let text = std::str::from_utf8(output).ok()?;
    let mut fields = text.split_ascii_whitespace();
    if fields.next()? != expected {
        return None;
    }
    match fields.next()? {
        "0" if fields.next().is_none() => Some(State::Running),
        "1" => Some(State::Exited(
            fields
                .next()
                .and_then(|code| code.parse().ok())
                .unwrap_or(1),
        )),
        _ => None,
    }
}

fn pane_id(output: Option<Output>) -> Option<String> {
    let output = output.filter(|output| output.status.success())?;
    let id = std::str::from_utf8(&output.bytes)
        .ok()?
        .trim_end_matches('\n');
    id.strip_prefix('%')?;
    pane_digits(id)?;
    Some(id.to_owned())
}

fn provider_arguments(
    path: &OsStr,
    binary: &Path,
    provider: Provider,
    directory: &Path,
) -> Option<Vec<String>> {
    let path = format!("PATH={}", path.to_str()?);
    let login = format!("{}={}", provider.config_variable(), directory.to_str()?);
    let operation: &[&str] = match provider {
        Provider::Anthropic => &["auth", "login", "--claudeai"],
        Provider::Openai => &["login", "--device-auth"],
    };
    let args = ["BROWSER=true", &path, &login, binary.to_str()?]
        .into_iter()
        .chain(operation.iter().copied());
    Some(
        args.map(|argument| escape_tmux_separator(argument.to_owned()))
            .collect(),
    )
}

async fn checked(client: Command) -> Result<Output, Failure> {
    let output = read(client, TIMEOUT, LIMIT, DIAGNOSTIC_LIMIT)
        .await
        .map_err(|_| Failure::PaneUnavailable)?;
    output
        .status
        .success()
        .then_some(output)
        .ok_or(Failure::PaneUnavailable)
}

#[cfg(test)]
async fn wait_for_fixture_exit(pane: &Pane) -> Option<u32> {
    for _ in 0..40 {
        if let Some(code) = pane.observe().await.unwrap().1 {
            return Some(code);
        }
        sleep(Duration::from_millis(25)).await;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_fast_provider_exit_is_owned_and_read_from_tmux() {
        if !crate::tmux_observation::available().await {
            return;
        }
        let path = std::env::var_os("PATH").unwrap();
        let helper = std::env::split_paths(&path)
            .map(|dir| dir.join("true"))
            .find(|file| file.is_file())
            .expect("native development environment supplies true");
        let id = login_id().unwrap();
        let pane = Pane::start(&id, &path, &helper, Provider::Anthropic, Path::new("/tmp"))
            .await
            .unwrap();
        assert_eq!(wait_for_fixture_exit(&pane).await, Some(0));
        assert_eq!(pane.submit("Synthetic1234").await, Err(Failure::Completed));
        pane.close().await.unwrap();
        pane.close().await.unwrap();
    }
}
