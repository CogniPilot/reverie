//! Process transport for the packaged Office's closed Docker effect ports.
use crate::{
    command_capture::{Capture, Output, ReadError},
    office_docker_create::PACKAGED_ENGINE_SOCKET,
};
use nix::{errno::Errno, sys::signal::Signal};
use reverie_contracts::resource_helper_failure::{is_read_only_probe, read_probe_lost_process};
use std::{io, os::unix::process::ExitStatusExt, time::Duration};
use tokio::process::Command;

const MAX_TIMEOUT_MS: u32 = 30_000;
const OUTPUT_LIMIT: usize = 1024 * 1024;

pub(crate) fn command() -> Command {
    let mut command = Command::new("/bin/docker");
    command
        .args(["--host", &format!("unix://{PACKAGED_ENGINE_SOCKET}")])
        .env_clear()
        .envs(
            ["PATH", "HOME"]
                .into_iter()
                .filter_map(|key| std::env::var_os(key).map(|value| (key, value))),
        );
    command
}

pub struct PackagedDockerCommand {
    capture: Capture,
    read_only_probe: bool,
}

pub struct CommandCompletion {
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub lost_resource_process: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CompletionFailure {
    Deadline,
    StdoutOverflow,
    StderrOverflow,
    Io,
}

impl PackagedDockerCommand {
    /// Start synchronously so the caller can dispatch in the scope that approved the effect.
    pub fn start(
        arguments: Vec<String>,
        input: Option<String>,
        timeout_ms: u32,
    ) -> Result<Self, String> {
        if !(1..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
            return Err("EINVAL".to_owned());
        }
        let read_only_probe = input.is_none() && is_read_only_probe(&arguments);
        let mut command = command();
        command.args(arguments);
        Capture::start(
            command,
            input,
            Duration::from_millis(u64::from(timeout_ms)),
            [OUTPUT_LIMIT; 2],
        )
        .map(|capture| Self {
            capture,
            read_only_probe,
        })
        .map_err(start_failure)
    }

    pub async fn finish(self) -> Result<CommandCompletion, CompletionFailure> {
        let output = self.capture.output().await.map_err(capture_failure)?;
        Ok(completion(output, self.read_only_probe))
    }
}

fn completion(output: Output, read_only_probe: bool) -> CommandCompletion {
    let diagnostic = String::from_utf8_lossy(&output.diagnostic);
    let lost_resource_process = read_only_probe
        && output.status.code() == Some(1)
        && output.bytes.is_empty()
        && read_probe_lost_process(&diagnostic);
    CommandCompletion {
        exit_code: output.status.code(),
        signal: output
            .status
            .signal()
            .and_then(|sig| Signal::try_from(sig).ok())
            .map(|sig| sig.as_str().to_owned()),
        stdout: String::from_utf8_lossy(&output.bytes).into_owned(),
        stderr: diagnostic.into_owned(),
        lost_resource_process,
    }
}

fn start_failure(error: io::Error) -> String {
    match error.raw_os_error().map(Errno::from_raw) {
        Some(errno) if errno != Errno::UnknownErrno => format!("{errno:?}"),
        _ => "EIO".to_owned(),
    }
}

fn capture_failure(value: ReadError) -> CompletionFailure {
    match value {
        ReadError::Unavailable => CompletionFailure::Io,
        ReadError::Deadline => CompletionFailure::Deadline,
        ReadError::StdoutOverflow => CompletionFailure::StdoutOverflow,
        ReadError::StderrOverflow => CompletionFailure::StderrOverflow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::ExitStatus;

    #[test]
    fn only_a_complete_probe_exit_one_with_no_stdout_earns_the_receipt() {
        let marker = b"BOXED_RESOURCE_PID_EXITED; effectIssued=false\n";
        let receipt = |raw_status, stdout: &[u8], stderr: &[u8], read_only_probe| {
            completion(
                Output {
                    status: ExitStatus::from_raw(raw_status),
                    bytes: stdout.to_vec(),
                    diagnostic: stderr.to_vec(),
                },
                read_only_probe,
            )
            .lost_resource_process
        };
        assert!(receipt(1 << 8, b"", marker, true));
        assert!(!receipt(1 << 8, b"", marker, false));
        assert!(!receipt(1 << 8, b"partial", marker, true));
        assert!(!receipt(0, b"", marker, true));
        assert!(!receipt(2 << 8, b"", marker, true));
        assert!(!receipt(Signal::SIGTERM as i32, b"", marker, true));
        assert!(!receipt(1 << 8, b"", &marker[..marker.len() - 1], true));
    }
}
