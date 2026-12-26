//! Bounded capture and settlement of installed client commands.
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::{
    io,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, Command},
    time::{Instant, timeout, timeout_at},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    Unavailable,
    Deadline,
    StdoutOverflow,
    StderrOverflow,
}

pub(crate) struct Output {
    pub(crate) status: ExitStatus,
    pub(crate) bytes: Vec<u8>,
    pub(crate) diagnostic: Vec<u8>,
}

pub(crate) async fn read(
    command: Command,
    deadline: Duration,
    stdout_limit: usize,
    stderr_limit: usize,
) -> Result<Output, ReadError> {
    Capture::start(command, None, deadline, [stdout_limit, stderr_limit])
        .map_err(|_| ReadError::Unavailable)?
        .output()
        .await
}

/// Own the exact CLI child from synchronous admission through cleanup.
pub(crate) struct Capture {
    child: Child,
    input: Option<String>,
    deadline: Instant,
    limits: [usize; 2],
}

impl Capture {
    pub(crate) fn start(
        mut command: Command,
        input: Option<String>,
        deadline: Duration,
        limits: [usize; 2],
    ) -> io::Result<Self> {
        let child = command
            .kill_on_drop(true)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self {
            child,
            input,
            deadline: Instant::now() + deadline,
            limits,
        })
    }

    pub(crate) async fn output(mut self) -> Result<Output, ReadError> {
        let result = timeout_at(self.deadline, self.collect())
            .await
            .unwrap_or(Err(ReadError::Deadline));
        if result.is_err() {
            terminate(&mut self.child).await;
        }
        result
    }

    async fn collect(&mut self) -> Result<Output, ReadError> {
        let stdout = self.child.stdout.take().ok_or(ReadError::Unavailable)?;
        let stderr = self.child.stderr.take().ok_or(ReadError::Unavailable)?;
        let stdin = self.child.stdin.take();
        let (bytes, diagnostic, ()) = tokio::try_join!(
            bounded_read(stdout, self.limits[0], ReadError::StdoutOverflow),
            bounded_read(stderr, self.limits[1], ReadError::StderrOverflow),
            supply_input(stdin.zip(self.input.take())),
        )?;
        let status = self
            .child
            .wait()
            .await
            .map_err(|_| ReadError::Unavailable)?;
        Ok(Output {
            status,
            bytes,
            diagnostic,
        })
    }
}

async fn supply_input(input: Option<(ChildStdin, String)>) -> Result<(), ReadError> {
    if let Some((mut stdin, input)) = input {
        // Early EOF from the child is observed through its eventual exit status.
        let _ = stdin.write_all(input.as_bytes()).await;
    }
    Ok(())
}

async fn bounded_read(
    reader: impl AsyncRead + Unpin,
    limit: usize,
    overflow: ReadError,
) -> Result<Vec<u8>, ReadError> {
    let mut bytes = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ReadError::Unavailable)?;
    if bytes.len() > limit {
        return Err(overflow);
    }
    Ok(bytes)
}

pub(crate) async fn terminate(child: &mut Child) {
    const CLEANUP: Duration = Duration::from_secs(1);
    // Only the child we started may be cancelled. Its service retains its state.
    if let Some(pid) = child.id().and_then(|pid| i32::try_from(pid).ok()) {
        let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
    }
    if !matches!(timeout(CLEANUP, child.wait()).await, Ok(Ok(_))) {
        let _ = child.start_kill();
        let _ = timeout(CLEANUP, child.wait()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn captures_a_completed_bounded_client_and_refuses_overflow() {
        let deadline = Duration::from_secs(10);
        let payload = || {
            let mut command = Command::new("printf");
            command.args(["%s", "123456"]);
            command
        };
        let output = read(payload(), deadline, 6, 6).await.unwrap();
        assert!(output.status.success());
        assert_eq!(output.bytes, b"123456");
        assert!(output.diagnostic.is_empty());
        assert!(matches!(
            read(payload(), deadline, 5, 6).await,
            Err(ReadError::StdoutOverflow)
        ));
    }

    #[tokio::test]
    async fn stops_the_owned_client_after_timeout() {
        let mut command = Command::new("sleep");
        command.arg("10");
        assert!(matches!(
            read(command, Duration::from_millis(20), 32, 32).await,
            Err(ReadError::Deadline)
        ));
    }

    #[tokio::test]
    async fn private_input_remains_on_stdin_and_closes_before_completion() {
        let private = "synthetic private input\n";
        let capture = Capture::start(
            Command::new("cat"),
            Some(private.to_owned()),
            Duration::from_secs(10),
            [64, 64],
        )
        .unwrap();
        let output = capture.output().await.unwrap();
        assert!(output.status.success());
        assert_eq!(output.bytes, private.as_bytes());
        assert!(output.diagnostic.is_empty());
    }
}
