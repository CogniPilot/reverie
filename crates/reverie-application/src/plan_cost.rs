//! One serialized queue for observing, publishing and reading session costs.
use reverie_core::plan_burn::{
    CostSample,
    sampling::{History, SAMPLE_MS, record},
};
use reverie_store::{StoreError, plan_cost};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, oneshot},
    task,
};

type Result<T> = std::result::Result<T, StoreError>;

pub struct Service(mpsc::Sender<Command>);

enum Command {
    Record(String, CostSample, oneshot::Sender<Result<()>>),
    Snapshot(oneshot::Sender<Result<History>>),
    Flush(oneshot::Sender<Result<()>>),
}

#[derive(Default)]
struct State {
    view: Option<History>,
    pending: History,
    last_attempt: Option<f64>,
}

impl Service {
    pub fn start(root: PathBuf) -> Option<Self> {
        if !root.is_absolute() {
            return None;
        }
        let (send, receive) = mpsc::channel(256);
        task::spawn(run(Arc::new(root), receive));
        Some(Self(send))
    }

    pub fn record(
        &self,
        session: String,
        cost: f64,
        at: Option<f64>,
    ) -> Option<oneshot::Receiver<Result<()>>> {
        let at = match at {
            Some(value) => value,
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis() as f64,
        };
        let (send, receive) = oneshot::channel();
        if session.is_empty()
            || session.len() > 400
            || !cost.is_finite()
            || cost < 0.0
            || !at.is_finite()
            || at < 0.0
        {
            let _ = send.send(Ok(()));
        } else {
            self.0
                .try_send(Command::Record(session, CostSample { at, cost }, send))
                .ok()?;
        }
        Some(receive)
    }

    pub fn snapshot(&self) -> Option<oneshot::Receiver<Result<History>>> {
        let (send, receive) = oneshot::channel();
        self.0.try_send(Command::Snapshot(send)).ok()?;
        Some(receive)
    }

    pub fn flush(&self) -> Option<oneshot::Receiver<Result<()>>> {
        let (send, receive) = oneshot::channel();
        self.0.try_send(Command::Flush(send)).ok()?;
        Some(receive)
    }
}

async fn run(root: Arc<PathBuf>, mut receive: mpsc::Receiver<Command>) {
    let mut state = State::default();
    while let Some(command) = receive.recv().await {
        let root = root.clone();
        let Ok(current) = task::spawn_blocking(move || {
            state.handle(&root, command);
            state
        })
        .await
        else {
            return;
        };
        state = current;
    }
}

impl State {
    fn handle(&mut self, root: &Path, command: Command) {
        match command {
            Command::Record(session, sample, reply) => {
                let _ = reply.send(self.record(root, &session, sample));
            }
            Command::Snapshot(reply) => {
                let _ = reply.send(self.load(root).cloned());
            }
            Command::Flush(reply) => {
                let _ = reply.send(self.flush(root));
            }
        }
    }

    fn load(&mut self, root: &Path) -> Result<&mut History> {
        if self.view.is_none() {
            self.view = Some(plan_cost::read(root)?.unwrap_or_default());
        }
        Ok(self.view.get_or_insert_with(History::new))
    }

    fn record(&mut self, root: &Path, session: &str, sample: CostSample) -> Result<()> {
        if !record(self.load(root)?, session, sample) {
            return Ok(());
        }
        record(&mut self.pending, session, sample);
        if self
            .last_attempt
            .is_none_or(|at| sample.at - at >= SAMPLE_MS as f64)
        {
            self.last_attempt = Some(sample.at);
            self.flush(root)?;
        }
        Ok(())
    }

    fn flush(&mut self, root: &Path) -> Result<()> {
        if !self.pending.is_empty() {
            self.view = Some(plan_cost::publish(root, &self.pending)?);
            self.pending.clear();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
