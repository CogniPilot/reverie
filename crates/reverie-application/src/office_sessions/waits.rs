//! Timed Office waits. The publisher and the timer settle under the same lock.
use reverie_core::session_waits::{
    Admission, Capacity, Completed, Completion, HookSignal, Kind, Limits, Registry, Request, Signal,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{sync::oneshot, time::Instant};

#[derive(Clone)]
pub struct Waits(Arc<Owner>);

struct Owner {
    epoch: Instant,
    state: Mutex<State>,
}

struct State {
    registry: Registry,
    replies: HashMap<u32, oneshot::Sender<Completion>>,
}

pub enum Admitted {
    Ready(Completion),
    Pending(Pending),
}

/// A single consumer owns cancellation, including if the response future is dropped.
pub struct Pending {
    waits: Waits,
    id: u32,
    deadline: Instant,
    reply: oneshot::Receiver<Completion>,
    timer: Option<tokio::task::JoinHandle<()>>,
}

impl Waits {
    pub fn new(limits: Limits) -> Self {
        Self(Arc::new(Owner {
            epoch: Instant::now(),
            state: Mutex::new(State {
                registry: Registry::new(limits),
                replies: HashMap::new(),
            }),
        }))
    }

    pub fn capacity(&self, session: &[u16], owner: Option<&[u16]>) -> Result<(), Capacity> {
        self.state().registry.capacity(session, owner)
    }

    pub fn count(&self, session: &[u16], kind: Kind) -> usize {
        self.state().registry.count(session, kind)
    }

    pub fn session_count(&self, session: &[u16]) -> usize {
        self.state().registry.session_count(session)
    }

    pub fn total_count(&self) -> usize {
        self.state().registry.total_count()
    }

    pub fn owner_count(&self, owner: &[u16]) -> usize {
        self.state().registry.owner_count(owner)
    }

    pub fn stopped(&self) -> bool {
        self.state().registry.stopped()
    }

    pub fn signal(
        &self,
        request: Request,
        until: Vec<Signal>,
        current: Option<Signal>,
        fresh: bool,
    ) -> Result<Admitted, Capacity> {
        self.admit(request, |registry, request| {
            registry.signal(request, until, current, fresh)
        })
    }

    pub fn signal_attached(
        &self,
        request: Request,
        until: Vec<Signal>,
        current: Option<Signal>,
        fresh: bool,
        attachment: u64,
    ) -> Result<Admitted, Capacity> {
        self.admit(request, |registry, request| {
            registry.signal_scoped(request, until, current, fresh, Some(attachment))
        })
    }

    pub fn output(
        &self,
        request: Request,
        needle: Vec<u16>,
        nocase: bool,
        text: &[u16],
    ) -> Result<Admitted, Capacity> {
        self.output_scoped(request, needle, nocase, text, None)
    }

    pub fn output_scoped(
        &self,
        request: Request,
        needle: Vec<u16>,
        nocase: bool,
        text: &[u16],
        recording: Option<u64>,
    ) -> Result<Admitted, Capacity> {
        self.admit(request, |registry, request| {
            registry.output_scoped(request, needle, nocase, text, recording)
        })
    }

    fn admit(
        &self,
        mut request: Request,
        register: impl FnOnce(&mut Registry, Request) -> Result<Admission, Capacity>,
    ) -> Result<Admitted, Capacity> {
        let now = Instant::now();
        request.started_ms = self.millis(now);
        let deadline = now + Duration::from_millis(u64::from(request.timeout_ms));
        let mut state = self.state();
        match register(&mut state.registry, request)? {
            Admission::Ready(result) => Ok(Admitted::Ready(result)),
            Admission::Pending(id) => {
                let (send, reply) = oneshot::channel();
                state.replies.insert(id, send);
                Ok(Admitted::Pending(Pending {
                    waits: self.clone(),
                    id,
                    deadline,
                    reply,
                    timer: None,
                }))
            }
        }
    }

    pub fn notify_signal(&self, session: &[u16], signal: Signal) -> usize {
        self.settle(|registry, now| registry.notify_signal(session, signal, now))
    }

    pub fn notify_hook(
        &self,
        session: &[u16],
        signal: HookSignal,
        attachment: Option<u64>,
    ) -> usize {
        self.settle(|registry, now| registry.notify_hook(session, signal, attachment, now))
    }

    pub fn notify_output(&self, session: &[u16], text: &[u16]) -> usize {
        self.settle(|registry, now| registry.notify_output(session, text, now))
    }

    pub fn notify_recorded_output(&self, session: &[u16], recording: u64, text: &[u16]) -> usize {
        self.settle(|registry, now| registry.notify_recorded_output(session, recording, text, now))
    }

    pub fn cancel_session(&self, session: &[u16]) -> usize {
        self.settle(|registry, now| registry.cancel_session(session, now))
    }

    pub fn fence_hooks(&self, session: &[u16], attachment: u64) -> usize {
        self.settle(|registry, now| registry.end_hook_waits(session, attachment, now))
    }

    /// Deliver the exit and release the other waits as one observation.
    pub fn end_session(&self, session: &[u16]) -> usize {
        self.settle(|registry, now| {
            let mut completed = registry.notify_signal(session, Signal::Exit, now);
            completed.extend(registry.cancel_session(session, now));
            completed
        })
    }

    pub fn end_pane_waits(&self, ids: &[u32], exited: bool) -> usize {
        self.settle(|registry, now| {
            ids.iter()
                .filter_map(|&id| registry.end_pane_wait(id, exited, now))
                .collect()
        })
    }

    pub fn stop(&self) -> usize {
        self.settle(Registry::stop)
    }

    pub fn abort(&self, id: u32) {
        let mut state = self.state();
        let completed = state.registry.abort(id, self.now());
        completed.into_iter().for_each(|result| state.reply(result));
    }

    fn timeout(&self, id: u32) {
        let mut state = self.state();
        let completed = state.registry.timeout(id, self.now());
        completed.into_iter().for_each(|result| state.reply(result));
    }

    fn settle(&self, finish: impl FnOnce(&mut Registry, u64) -> Vec<Completed>) -> usize {
        let mut state = self.state();
        let completed = finish(&mut state.registry, self.now());
        let count = completed.len();
        for result in completed {
            state.reply(result);
        }
        count
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn millis(&self, now: Instant) -> u64 {
        now.duration_since(self.0.epoch).as_millis() as u64
    }

    fn now(&self) -> u64 {
        self.millis(Instant::now())
    }
}

impl State {
    fn reply(&mut self, completed: Completed) {
        if let Some(sender) = self.replies.remove(&completed.id) {
            let _ = sender.send(completed.result);
        }
    }
}

impl Pending {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub async fn release(self) -> Option<Completion> {
        self.waits.abort(self.id);
        self.complete().await
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn arm_before_handoff(&mut self, runtime: &tokio::runtime::Handle) {
        let waits = self.waits.clone();
        let id = self.id;
        let deadline = self.deadline;
        self.timer = Some(runtime.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            waits.timeout(id);
        }));
    }

    pub async fn complete(mut self) -> Option<Completion> {
        match tokio::time::timeout_at(self.deadline, &mut self.reply).await {
            Ok(received) => received.ok(),
            Err(_) => {
                self.waits.timeout(self.id);
                (&mut self.reply).await.ok()
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
        self.waits.abort(self.id);
    }
}
