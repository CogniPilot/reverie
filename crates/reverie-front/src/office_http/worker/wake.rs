//! Only the standalone Office schedules wakes for its retained boxed workers.
use super::{
    CancellationToken, InputOwner, Registry, Runtime, Workers, boxed_worker, employee_caller,
    provider_target, registry_current,
};
use crate::owner_identity::now_ms;
use reverie_contracts::docker_worker_source::StockProvider;
use reverie_core::chat_delivery::{WakePrompt, wake_prompt};
use reverie_host::engine_metadata::{BoxedWake, WakeResult, WakeScope, WakeStep};
use reverie_store::{
    chat_database::office_rooms::NativeWakeBatch,
    chat_pending_delivery::{Store, WakeClaim},
};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

const POLL: Duration = Duration::from_secs(2);
const SPACING: Duration = Duration::from_secs(8);
const TURN: Duration = Duration::from_secs(12);

pub(in crate::office_http) struct WorkerLane {
    cancel: CancellationToken,
    task: JoinHandle<io::Result<()>>,
}

impl WorkerLane {
    pub(super) fn start(
        run: impl FnOnce(&CancellationToken) -> io::Result<()> + Send + 'static,
    ) -> Self {
        let cancel = CancellationToken::new();
        let running = cancel.clone();
        Self {
            cancel,
            task: tokio::task::spawn_blocking(move || run(&running)),
        }
    }

    pub(in crate::office_http) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(in crate::office_http) async fn stop(mut self) -> io::Result<()> {
        self.cancel();
        tokio::time::timeout(super::super::FRONT_TIMEOUT, &mut self.task)
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?
    }
}

impl Drop for WorkerLane {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Workers {
    pub(in crate::office_http) fn start_wakes(&self) -> Option<WorkerLane> {
        let runtime = self.runtime.as_ref()?.try_lock().ok()?;
        let scheduler = Scheduler::open(&runtime)?;
        Some(WorkerLane::start(move |cancel| scheduler.run(cancel)))
    }
}

struct Scheduler {
    root: PathBuf,
    data: Arc<InputOwner>,
    registry: Arc<Mutex<Registry>>,
    terminal: BoxedWake,
    after: String,
    recent: HashMap<String, Instant>,
}

impl Scheduler {
    fn open(runtime: &Runtime) -> Option<Self> {
        Some(Self {
            root: runtime.root.clone(),
            data: runtime.data.clone(),
            registry: runtime.registry.clone(),
            terminal: BoxedWake::open().ok()?,
            after: String::new(),
            recent: HashMap::new(),
        })
    }

    fn run(mut self, cancel: &CancellationToken) -> io::Result<()> {
        while !cancel.is_cancelled() {
            self.tick(cancel);
            if !cancel.is_cancelled() {
                thread::sleep(POLL);
            }
        }
        self.terminal
            .close(Instant::now() + POLL)
            .map_err(io::Error::other)
    }

    fn current(&self) -> bool {
        registry_current(&self.root, &self.data, &self.registry)
    }

    fn tick(&mut self, cancel: &CancellationToken) {
        if !self.current() {
            return;
        }
        let ledger = self.root.join("chat-pending-delivery.db");
        let Ok(sessions) = Store::scheduled_sessions(&ledger, &self.after) else {
            return;
        };
        if sessions.is_empty() {
            self.after.clear();
            return;
        }
        self.recent.retain(|_, at| at.elapsed() < SPACING);
        for session in sessions {
            self.after.clone_from(&session);
            if cancel.is_cancelled() {
                break;
            }
            if self.recent.contains_key(&session) {
                continue;
            }
            if self.try_wake(&session, cancel).is_some() {
                self.recent.insert(session, Instant::now());
                break;
            }
        }
    }

    fn try_wake(&self, session: &str, cancel: &CancellationToken) -> Option<()> {
        let selected = boxed_worker::scheduled_candidate(&self.root, session).ok()??;
        let provider = selected.provider();
        if provider == StockProvider::OpenCode {
            return None;
        }
        let current = || {
            !cancel.is_cancelled()
                && self.current()
                && boxed_worker::scheduled_candidate(&self.root, session)
                    .is_ok_and(|candidate| candidate.as_ref() == Some(&selected))
        };
        let target = provider_target(&self.registry.lock().ok()?.config, &selected)?;
        let deadline = Instant::now() + TURN;
        let original = self
            .terminal
            .observe(&target, deadline, cancel, current)
            .ok()?;
        let caller = employee_caller(selected.binding(), original.pane.pid)?;
        let batch = NativeWakeBatch::prepare(&self.root, &caller, now_ms()).ok()??;
        let scope = WakeScope {
            target: &target,
            original: &original,
            provider,
            deadline,
            cancellation: cancel,
        };
        let plain = wake_prompt(std::iter::empty());
        // Old worker images fail the read-only helper probe. The batch stays queued.
        if self.terminal.run(
            &scope,
            WakeStep::Inspect,
            WakePrompt::parse(&plain)?,
            current,
        ) != WakeResult::Empty
        {
            return None;
        }
        let _flight = self.data.begin_input(session)?;
        let (mut store, _) =
            Store::open(&self.root.join("chat-pending-delivery.db"), false).ok()?;
        let WakeClaim::Ready(text) = store.claim(session, batch.ids()).ok()?? else {
            return None;
        };
        let prompt = WakePrompt::parse(&text)?;
        let active = || current() && batch.still_claimed(&self.root, now_ms()).unwrap_or(false);
        match self.dispatch(&scope, prompt, &active) {
            Submission::Confirmed => {
                let _ = store.remove(batch.ids());
            }
            Submission::Unissued => {
                let _ = store.requeue_unissued(session, batch.ids());
            }
            Submission::Held => {}
        }
        Some(())
    }

    fn dispatch(
        &self,
        scope: &WakeScope<'_>,
        prompt: WakePrompt<'_>,
        current: &impl Fn() -> bool,
    ) -> Submission {
        match self.terminal.run(scope, WakeStep::Stage, prompt, current) {
            WakeResult::Refused => return Submission::Unissued,
            WakeResult::Issued => {}
            _ => return Submission::Held,
        }
        if !self.await_evidence(scope, prompt, current, WakeResult::Present)
            || self.terminal.run(scope, WakeStep::Enter, prompt, current) != WakeResult::Issued
            || !self.await_evidence(scope, prompt, current, WakeResult::Empty)
        {
            return Submission::Held;
        }
        Submission::Confirmed
    }

    fn await_evidence(
        &self,
        scope: &WakeScope<'_>,
        prompt: WakePrompt<'_>,
        current: &impl Fn() -> bool,
        expected: WakeResult,
    ) -> bool {
        while current() && Instant::now() < scope.deadline {
            thread::sleep(Duration::from_millis(150));
            let visible = self.terminal.run(scope, WakeStep::Inspect, prompt, current);
            if visible == expected {
                return true;
            }
            if visible == WakeResult::Unavailable {
                break;
            }
        }
        false
    }
}

enum Submission {
    Confirmed,
    Unissued,
    Held,
}
