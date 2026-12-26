//! Bounded output and settlement for fixed commands launched by the worker.
use crate::install::{Failure, Result};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    time::timeout,
};
use zeroize::Zeroizing;

pub(crate) struct Output {
    pub(crate) stdout: Zeroizing<Vec<u8>>,
    pub(crate) stderr: Zeroizing<Vec<u8>>,
}

pub(crate) fn run(command: Command, deadline: Duration, limit: usize) -> Result<Output> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Failure::new("worker-process-runtime", error))?;
    runtime.block_on(capture(command, deadline, limit))
}

pub(crate) async fn capture(
    mut command: Command,
    deadline: Duration,
    limit: usize,
) -> Result<Output> {
    let mut child = command
        .process_group(0)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Failure::new("worker-process-spawn", error))?;
    let result = timeout(deadline, collect(&mut child, limit))
        .await
        .unwrap_or_else(|_| Err(Failure::refused("worker-process-deadline")));
    if result.is_err() {
        terminate(&mut child).await;
    }
    result
}

async fn terminate(child: &mut Child) {
    if let Some(id) = child.id().and_then(|id| i32::try_from(id).ok()) {
        let _ = killpg(Pid::from_raw(id), Signal::SIGKILL);
        let _ = child.start_kill();
        let _ = timeout(Duration::from_secs(1), child.wait()).await;
    }
}

async fn collect(child: &mut Child, limit: usize) -> Result<Output> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Failure::refused("worker-process-stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| Failure::refused("worker-process-stderr"))?;
    let (stdout, stderr) = tokio::try_join!(bounded(stdout, limit), bounded(stderr, limit))?;
    let status = child
        .wait()
        .await
        .map_err(|error| Failure::new("worker-process-wait", error))?;
    if !status.success() {
        return Err(Failure::refused("worker-process-exit"));
    }
    Ok(Output { stdout, stderr })
}

async fn bounded(stream: impl AsyncRead + Unpin, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    stream
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| Failure::new("worker-process-read", error))?;
    if bytes.len() > limit {
        return Err(Failure::refused("worker-process-output-limit"));
    }
    Ok(bytes)
}
