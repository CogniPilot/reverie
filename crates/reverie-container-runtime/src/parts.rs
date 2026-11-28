//! The optional parts of the office container: the model relay, GPU telemetry and private access.
//!
//! None of them may end the container. Each runs under [`supervise`]: a part that exits, cannot
//! be started or stops answering is started again after the shared [`Backoff`] (5 seconds,
//! doubling up to 5 minutes, from 5 seconds again once it has run for 10 minutes), for as long
//! as the container runs. What every part is doing is published in [`Board`], a JSON file in the
//! private runtime directory that the website reads (`REVERIE_RUNTIME_STATUS_FILE`).
use crate::model::backoff::{Backoff, STABLE};
use serde::Serialize;
use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::{Child, Command};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

/// What one part is doing, as the website shows it.
#[derive(Clone, Debug, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "state"
)]
pub(crate) enum PartState {
    Starting,
    Running {
        since: u64,
    },
    /// It ended, could not start or stopped answering, and is started again at `next_try_at`.
    Failing {
        reason: String,
        failures: u32,
        next_try_at: u64,
        since: u64,
    },
    Stopped,
}

/// How one attempt of a part ended.
pub(crate) enum Outcome {
    /// The container is stopping.
    Stopped,
    Failed(String),
}

pub(crate) fn epoch_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |elapsed| {
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    })
}

/// The published state of every optional part.
pub(crate) struct Board {
    path: PathBuf,
    parts: Mutex<BTreeMap<&'static str, PartState>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    updated_at: u64,
    parts: &'a BTreeMap<&'static str, PartState>,
}

impl Board {
    pub(crate) fn new(path: PathBuf) -> Arc<Self> {
        let board = Arc::new(Self {
            path,
            parts: Mutex::new(BTreeMap::new()),
        });
        board.publish(&BTreeMap::new());
        board
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn set(&self, name: &'static str, state: PartState) {
        let parts = {
            let mut parts = self
                .parts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            parts.insert(name, state);
            parts.clone()
        };
        self.publish(&parts);
    }

    /// Written whole and renamed into place, so the website never reads half a file. A write
    /// that fails leaves the previous one; the website judges its age.
    fn publish(&self, parts: &BTreeMap<&'static str, PartState>) {
        let snapshot = Snapshot {
            updated_at: epoch_ms(SystemTime::now()),
            parts,
        };
        let Ok(mut bytes) = serde_json::to_vec(&snapshot) else {
            return;
        };
        bytes.push(b'\n');
        let temporary = self.path.with_extension("json.tmp");
        if std::fs::write(&temporary, bytes).is_ok() {
            let _ = std::fs::rename(&temporary, &self.path);
        }
    }
}

/// Reports a running attempt to the board. Given to every attempt.
pub(crate) struct Reporter {
    board: Arc<Board>,
    name: &'static str,
}

impl Reporter {
    pub(crate) fn running(&self) {
        self.board.set(
            self.name,
            PartState::Running {
                since: epoch_ms(SystemTime::now()),
            },
        );
    }
}

/// Resolves once the container is stopping.
pub(crate) async fn stopping(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopping| *stopping).await;
}

/// Runs `attempt` again and again until the container stops, with backoff between failures.
pub(crate) fn supervise<F, Fut>(
    name: &'static str,
    board: Arc<Board>,
    mut stop: watch::Receiver<bool>,
    mut attempt: F,
) -> JoinHandle<()>
where
    F: FnMut(Reporter, watch::Receiver<bool>) -> Fut + Send + 'static,
    Fut: Future<Output = Outcome> + Send,
{
    tokio::spawn(async move {
        let mut backoff = Backoff::default();
        loop {
            board.set(name, PartState::Starting);
            let started = Instant::now();
            let reporter = Reporter {
                board: Arc::clone(&board),
                name,
            };
            let Outcome::Failed(reason) = attempt(reporter, stop.clone()).await else {
                break;
            };
            if started.elapsed() >= STABLE {
                backoff.reset();
            }
            let wait = backoff.next();
            eprintln!("{name} {reason}; started again in {}s", wait.as_secs());
            let now = SystemTime::now();
            board.set(
                name,
                PartState::Failing {
                    reason,
                    failures: backoff.failures(),
                    next_try_at: epoch_ms(now + wait),
                    since: epoch_ms(now),
                },
            );
            tokio::select! {
                () = sleep(wait) => {}
                () = stopping(&mut stop) => break,
            }
        }
        board.set(name, PartState::Stopped);
    })
}

/// A part that stopped answering, by a check of its own. `None` means it has no such check.
pub(crate) type Liveness = Option<Box<dyn FnMut() -> Option<String> + Send>>;

/// How often a part's own check is made.
const LIVENESS_INTERVAL: Duration = Duration::from_millis(250);

async fn unresponsive(liveness: &mut Liveness) -> String {
    let Some(check) = liveness else {
        return std::future::pending().await;
    };
    loop {
        sleep(LIVENESS_INTERVAL).await;
        if let Some(reason) = check() {
            return reason;
        }
    }
}

fn exited(result: std::io::Result<ExitStatus>) -> String {
    match result {
        Ok(status) => format!("exited: {status}"),
        Err(error) => format!("could not be waited for: {error}"),
    }
}

/// One attempt of a part that is a child process: it is started, then waited for until it exits,
/// stops answering its own check or the container stops.
pub(crate) async fn child(
    command: crate::config::Result<Command>,
    reporter: Reporter,
    mut stop: watch::Receiver<bool>,
    mut liveness: Liveness,
) -> Outcome {
    let spawned = command.and_then(|mut command| Ok(command.kill_on_drop(true).spawn()?));
    let mut child: Child = match spawned {
        Ok(child) => child,
        Err(error) => return Outcome::Failed(format!("could not start: {error}")),
    };
    reporter.running();
    tokio::select! {
        result = child.wait() => Outcome::Failed(exited(result)),
        reason = unresponsive(&mut liveness) => {
            crate::stop(&mut child).await;
            Outcome::Failed(reason)
        }
        () = stopping(&mut stop) => {
            crate::stop(&mut child).await;
            Outcome::Stopped
        }
    }
}

/// The check of a part that must refresh `file` at least once per `limit`, counted from its start.
pub(crate) fn refreshes(file: PathBuf, limit: Duration) -> Liveness {
    let started = SystemTime::now();
    Some(Box::new(move || {
        let modified = std::fs::metadata(&file)
            .and_then(|metadata| metadata.modified())
            .unwrap_or(started)
            .max(started);
        let age = SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default();
        (age > limit).then(|| format!("wrote nothing for {}s", limit.as_secs()))
    }))
}

#[cfg(test)]
mod tests {
    use super::{Board, Outcome, Reporter, stopping, supervise};
    use crate::RuntimeDirectory;
    use serde_json::Value;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::sync::watch;

    fn published(board: &Board) -> Value {
        serde_json::from_slice(&std::fs::read(board.path()).unwrap()).unwrap()
    }

    /// Fails its first attempt, then runs until the container stops.
    async fn attempt(
        number: usize,
        reporter: Reporter,
        mut stop: watch::Receiver<bool>,
    ) -> Outcome {
        if number == 0 {
            return Outcome::Failed("the daemon refused".into());
        }
        reporter.running();
        stopping(&mut stop).await;
        Outcome::Stopped
    }

    async fn running(board: &Board) {
        while published(board)["parts"]["access"]["state"] != "running" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn a_part_that_is_no_process_fails_is_tried_again_and_stops_with_the_container() {
        let directory = RuntimeDirectory::new().unwrap();
        let board = Board::new(directory.0.join("runtime.json"));
        let (stop, stopped) = watch::channel(false);
        let attempts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&attempts);
        let task = supervise(
            "access",
            Arc::clone(&board),
            stopped,
            move |reporter, stop| attempt(counted.fetch_add(1, Ordering::SeqCst), reporter, stop),
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        let failing = &published(&board)["parts"]["access"];
        assert_eq!(failing["state"], "failing", "{failing}");
        assert_eq!(failing["reason"], "the daemon refused");
        tokio::time::timeout(Duration::from_secs(9), running(&board))
            .await
            .unwrap();
        stop.send(true).unwrap();
        task.await.unwrap();
        assert_eq!(published(&board)["parts"]["access"]["state"], "stopped");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }
}
