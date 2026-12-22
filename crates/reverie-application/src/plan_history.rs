//! Per-office sampling, retry and forecast state shared by native frontends.
mod projection;
pub mod rows;

use projection::{Projections, project};
use reverie_contracts::{
    plan_burn_v1::Cache,
    plan_usage_history_v1::{History, MAX_REQUEST_BYTES, Refresh},
};
use reverie_store::plan_usage_history::{Samples, refresh};
use serde::{Serialize, Serializer};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, oneshot},
    task,
};

pub struct Service(mpsc::UnboundedSender<Command>);

pub enum Input {
    Observed(Refresh),
    Wire(String),
}

enum Command {
    Work(Work),
    Settled(oneshot::Sender<()>),
}

enum Work {
    Sample(Input, oneshot::Sender<Snapshot>),
    Rows(RowInput, oneshot::Sender<Option<rows::View>>),
}

enum RowInput {
    Wire(String),
    Current(rows::Request),
}

#[derive(Default)]
struct State {
    history: Arc<History>,
    pending: History,
    checks: BTreeMap<String, Cache>,
    saved_at: Option<u64>,
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(serialize_with = "history_wire")]
    history: Arc<History>,
    stale_before: Option<f64>,
    error: Option<String>,
    saved_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
    #[serde(flatten)]
    forecasts: Projections,
}

fn history_wire<S: Serializer>(history: &History, serializer: S) -> Result<S::Ok, S::Error> {
    history.serialize(serializer)
}

impl Service {
    pub fn start(root: PathBuf) -> Option<Self> {
        Self::start_at(root, clock_ms().unwrap_or_default())
    }

    pub fn start_at(root: PathBuf, server_started_at: u64) -> Option<Self> {
        if !root.is_absolute() {
            return None;
        }
        let (send, recv) = mpsc::unbounded_channel();
        task::spawn(run(Arc::new(root), recv, server_started_at));
        Some(Self(send))
    }

    pub fn submit(&self, input: Input) -> Option<oneshot::Receiver<Snapshot>> {
        let (send, recv) = oneshot::channel();
        self.0.send(Command::Work(Work::Sample(input, send))).ok()?;
        Some(recv)
    }

    pub fn settled(&self) -> Option<oneshot::Receiver<()>> {
        let (send, recv) = oneshot::channel();
        self.0.send(Command::Settled(send)).ok()?;
        Some(recv)
    }

    pub fn rows(&self, input: String) -> Option<oneshot::Receiver<Option<rows::View>>> {
        self.request_rows(RowInput::Wire(input))
    }

    pub fn current_rows(
        &self,
        input: rows::Request,
    ) -> Option<oneshot::Receiver<Option<rows::View>>> {
        self.request_rows(RowInput::Current(input))
    }

    fn request_rows(&self, input: RowInput) -> Option<oneshot::Receiver<Option<rows::View>>> {
        let (reply, receive) = oneshot::channel();
        self.0.send(Command::Work(Work::Rows(input, reply))).ok()?;
        Some(receive)
    }
}

async fn run(root: Arc<PathBuf>, mut recv: mpsc::UnboundedReceiver<Command>, started: u64) {
    let mut state = State::default();
    while let Some(command) = recv.recv().await {
        let work = match command {
            Command::Work(work) => work,
            Command::Settled(reply) => {
                let _ = reply.send(());
                continue;
            }
        };
        let root = root.clone();
        let work = task::spawn_blocking(move || {
            state.respond(&root, work, started);
            state
        });
        let Ok(owned) = work.await else { break };
        state = owned;
    }
}

fn clock_ms() -> Option<u64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(elapsed.as_millis()).ok()
}

impl State {
    fn respond(&mut self, root: &Path, work: Work, started: u64) {
        match work {
            Work::Sample(input, reply) => {
                let _ = reply.send(self.exchange(root, input));
            }
            Work::Rows(input, reply) => {
                let request = match input {
                    RowInput::Wire(wire) => rows::decode(&wire),
                    RowInput::Current(request) => Some(request),
                };
                let view = request.and_then(|request| {
                    let (refresh, accounts) = request.prepare();
                    rows::View::new(accounts, self.refresh(root, refresh), started)
                });
                let _ = reply.send(view);
            }
        }
    }

    fn exchange(&mut self, root: &Path, input: Input) -> Snapshot {
        let request = match input {
            Input::Observed(request) => Some(request),
            Input::Wire(wire) if wire.len() <= MAX_REQUEST_BYTES => {
                serde_json::from_str(&wire).ok()
            }
            Input::Wire(_) => None,
        };
        let Some(request) = request else {
            return self.snapshot(None, Some("NATIVE_UNAVAILABLE"), Projections::default());
        };
        self.refresh(root, request)
    }

    fn refresh(&mut self, root: &Path, mut request: Refresh) -> Snapshot {
        let now = request.at.as_f64().expect("JSON number is finite");
        for plan in &mut request.forecasts {
            if let Some(burn) = plan.burn.as_mut() {
                burn.cached = self.checks.get(&plan.account).copied();
            }
        }
        let receipt = refresh(Samples {
            root,
            at: request.at,
            observations: request.observations,
            pending: std::mem::take(&mut self.pending),
        });
        let mut forecasts = project(
            request.forecasts,
            receipt.history.as_ref(),
            request.move_impact,
            now,
        );
        if let Some(history) = receipt.history {
            self.history = Arc::new(history);
        }
        if receipt.saved {
            self.saved_at = clock_ms();
        }
        self.pending = receipt.pending;
        for (account, receipt) in &mut forecasts.projections {
            if let Some(cache) = receipt.burn_cache.take() {
                self.checks.insert(account.clone(), cache);
            }
        }
        self.snapshot(Some(receipt.stale_before), receipt.error_code, forecasts)
    }

    fn snapshot(
        &mut self,
        stale_before: Option<f64>,
        error_code: Option<&str>,
        forecasts: Projections,
    ) -> Snapshot {
        let error = error_code.map(|code| match code {
            "NATIVE_UNAVAILABLE" => "Usage history service is unavailable. Showing the last available history.".into(),
            code => format!("Usage history could not be saved ({code}); new samples live only until the server restarts."),
        });
        let warning = error
            .as_ref()
            .filter(|message| Some(*message) != self.error.as_ref())
            .cloned();
        self.error = error;
        Snapshot {
            history: self.history.clone(),
            stale_before,
            error: self.error.clone(),
            saved_at: self.saved_at,
            warning,
            forecasts,
        }
    }
}

#[cfg(test)]
mod tests;
