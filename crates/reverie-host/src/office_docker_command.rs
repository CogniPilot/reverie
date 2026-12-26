//! Transport for the packaged Office's closed Docker effect ports.
mod pinned_image;

use crate::{
    command_capture::{Capture, Output, ReadError},
    office_docker_transport::PACKAGED_ENGINE_SOCKET,
};
use nix::{errno::Errno, sys::signal::Signal};
use pinned_image::PinnedImageRead;
use reverie_contracts::{
    resource_helper_failure::{is_read_only_probe, read_probe_lost_process},
    worker_image_switch::WorkerImageId,
};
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

pub struct PackagedDockerCommand(Transport);

enum Transport {
    Process {
        capture: Box<Capture>,
        read_only_probe: bool,
    },
    PinnedImage(PinnedImageRead),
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
        Self::start_capture(arguments, input, timeout_ms)
    }

    /// Immutable image metadata has a closed read-only Engine endpoint.
    pub fn start_default(arguments: Vec<String>, input: Option<String>) -> Result<Self, String> {
        if let Some(image) = pinned_image_id(&arguments, input.is_none()) {
            return Ok(Self(Transport::PinnedImage(PinnedImageRead::new(image))));
        }
        Self::start_capture(arguments, input, MAX_TIMEOUT_MS)
    }

    fn start_capture(
        arguments: Vec<String>,
        input: Option<String>,
        timeout_ms: u32,
    ) -> Result<Self, String> {
        let read_only_probe = input.is_none() && is_read_only_probe(&arguments);
        let mut command = command();
        command.args(arguments);
        Capture::start(
            command,
            input,
            Duration::from_millis(u64::from(timeout_ms)),
            [OUTPUT_LIMIT; 2],
        )
        .map(|capture| {
            Self(Transport::Process {
                capture: Box::new(capture),
                read_only_probe,
            })
        })
        .map_err(start_failure)
    }

    pub async fn finish(self) -> Result<CommandCompletion, CompletionFailure> {
        match self.0 {
            Transport::PinnedImage(read) => read.finish().await,
            Transport::Process {
                capture,
                read_only_probe,
            } => {
                let output = capture.output().await.map_err(capture_failure)?;
                Ok(completion(output, read_only_probe))
            }
        }
    }
}

fn pinned_image_id(arguments: &[String], without_input: bool) -> Option<WorkerImageId> {
    if without_input
        && let [object, verb, image] = arguments
        && object == "image"
        && verb == "inspect"
    {
        return WorkerImageId::parse(image).ok();
    }
    None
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
    fn only_the_fixed_pinned_metadata_read_uses_the_closed_endpoint() {
        let id = format!("sha256:{}", "a".repeat(64));
        let pinned = |args: &[&str], without_input| {
            let arguments = args.iter().map(ToString::to_string).collect::<Vec<_>>();
            pinned_image_id(&arguments, without_input).is_some()
        };
        assert!(pinned(&["image", "inspect", &id], true));
        assert!(!pinned(&["image", "inspect", &id], false));
        assert!(!pinned(&["image", "inspect", "latest"], true));
        assert!(!pinned(
            &["image", "inspect", &id, "--format={{.Id}}"],
            true
        ));
        assert!(!pinned(&["container", "inspect", &id], true));
        assert!(!pinned(&["image", "rm", &id], true));
        assert_eq!(
            PackagedDockerCommand::start(Vec::new(), None, MAX_TIMEOUT_MS + 1).err(),
            Some("EINVAL".to_owned())
        );
    }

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
