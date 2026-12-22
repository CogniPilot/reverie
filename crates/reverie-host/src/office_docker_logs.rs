//! The packaged Office reads one exact exited helper's logs and retains only a class.
use crate::{command_capture, office_docker_command};
use reverie_contracts::resource_helper_failure::ResourceHelperFailure;
use reverie_core::ids::ContainerId;
use std::time::Duration;
use tokio::process::Command;

const LOG_LIMIT: usize = 16384;
const TIMEOUT: Duration = Duration::from_secs(30);

pub async fn helper_failure(container: &ContainerId) -> ResourceHelperFailure {
    let output =
        command_capture::read(logs_command(container), TIMEOUT, LOG_LIMIT, LOG_LIMIT).await;
    match output {
        Ok(output) => classify_capture(output),
        Err(_) => ResourceHelperFailure::Unknown,
    }
}

fn logs_command(container: &ContainerId) -> Command {
    let mut command = office_docker_command::command();
    command.args(["container", "logs", container.as_str()]);
    command
}

fn classify_capture(output: command_capture::Output) -> ResourceHelperFailure {
    if output.status.success() && output.bytes.is_empty() {
        ResourceHelperFailure::classify(&String::from_utf8_lossy(&output.diagnostic))
    } else {
        ResourceHelperFailure::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn uses_only_the_fixed_engine_and_exact_helper_id() {
        let id = ContainerId::parse(&"a".repeat(64)).unwrap();
        let command = logs_command(&id);
        let command = command.as_std();
        assert_eq!(command.get_program(), "/bin/docker");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--host",
                "unix:///run/reverie-engine/docker.sock",
                "container",
                "logs",
                id.as_str()
            ]
        );
        assert!(
            command
                .get_envs()
                .all(|(key, _)| key == "PATH" || key == "HOME")
        );
    }

    #[test]
    fn classifies_only_a_completed_log_read_with_empty_stdout() {
        let diagnostic = b"BOXED_RESOURCE_PID_EXITED; effectIssued=false\n";
        let classify = |code, stdout: &[u8], stderr: &[u8]| {
            classify_capture(command_capture::Output {
                status: std::process::ExitStatus::from_raw(code),
                bytes: stdout.to_vec(),
                diagnostic: stderr.to_vec(),
            })
        };
        assert_eq!(
            classify(0, b"", diagnostic),
            ResourceHelperFailure::LostProcess
        );
        assert_eq!(
            classify(256, b"", diagnostic),
            ResourceHelperFailure::Unknown
        );
        assert_eq!(
            classify(0, b"{}\n", diagnostic),
            ResourceHelperFailure::Unknown
        );
        assert_eq!(classify(0, b"", b""), ResourceHelperFailure::Unknown);
        assert_eq!(
            classify(0, b"", &vec![b'x'; LOG_LIMIT]),
            ResourceHelperFailure::Unknown
        );
    }
}
