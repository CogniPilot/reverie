use super::OfficeMaintenanceMode;
use napi::{
    Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::token_maintenance::{Mode, Next, TokenMaintenance, Trigger};
use std::{
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::time::{Instant, sleep_until};

pub(super) type State = Arc<Mutex<TokenMaintenance>>;
pub(in crate::node) type Dispatch = ThreadsafeFunction<
    OfficeMaintenanceTurn,
    Promise<bool>,
    OfficeMaintenanceTurn,
    Status,
    false,
    true,
>;
pub(in crate::node) type Completed =
    ThreadsafeFunction<OfficeMaintenanceOutcome, (), OfficeMaintenanceOutcome, Status, false, true>;

enum Decision {
    Pending,
    Retry(u32),
    Write,
    Retired,
}

/// A single opportunity for the console to observe working state and dispatch.
#[napi]
pub struct OfficeMaintenanceTurn {
    state: State,
    generation: u32,
    decision: Arc<Mutex<Decision>>,
}

#[napi]
impl OfficeMaintenanceTurn {
    #[napi]
    pub fn command(&self, working: bool) -> Option<Utf16String> {
        let mut decision = lock(&self.decision);
        if !matches!(*decision, Decision::Pending) {
            return None;
        }
        match lock(&self.state).next(self.generation, working)? {
            Next::Retry(delay) => {
                *decision = Decision::Retry(delay);
                None
            }
            Next::Write(command) => {
                *decision = Decision::Write;
                Some(command.into())
            }
        }
    }

    #[napi]
    pub fn write_current(&self) -> bool {
        matches!(*lock(&self.decision), Decision::Write)
            && lock(&self.state).is_writing(self.generation)
    }

    #[napi]
    pub fn retire(&self) {
        *lock(&self.decision) = Decision::Retired;
        lock(&self.state).abandon(self.generation);
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeMaintenanceOutcome {
    pub generation: u32,
    pub mode: OfficeMaintenanceMode,
    pub tokens: f64,
    pub threshold: f64,
    pub prompt: Option<Utf16String>,
}

pub(super) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) async fn run(
    state: State,
    trigger: Trigger,
    tokens: f64,
    dispatch: Dispatch,
    completed: Completed,
) {
    let mut delay = trigger.delay;
    loop {
        sleep_until(due(delay)).await;
        let decision = Arc::new(Mutex::new(Decision::Pending));
        let turn = OfficeMaintenanceTurn {
            state: Arc::clone(&state),
            generation: trigger.generation,
            decision: Arc::clone(&decision),
        };
        let confirmed = match dispatch.call_async_catch(turn).await {
            Ok(result) => result.await.unwrap_or(false),
            Err(_) => false,
        };
        let settled = mem::replace(&mut *lock(&decision), Decision::Retired);
        match settled {
            Decision::Retry(retry) => delay = retry,
            Decision::Write => {
                complete(state, trigger, tokens, confirmed, completed).await;
                return;
            }
            Decision::Pending | Decision::Retired => {
                lock(&state).abandon(trigger.generation);
                return;
            }
        }
    }
}

async fn complete(
    state: State,
    trigger: Trigger,
    tokens: f64,
    confirmed: bool,
    completed: Completed,
) {
    let Some((deadline, outcome)) = completion(&state, &trigger, tokens, confirmed) else {
        return;
    };
    if let Some(outcome) = outcome {
        let _ = completed.call_async_catch(outcome).await;
    }
    sleep_until(deadline).await;
    lock(&state).finish(trigger.generation);
}

fn completion(
    state: &State,
    trigger: &Trigger,
    tokens: f64,
    confirmed: bool,
) -> Option<(Instant, Option<OfficeMaintenanceOutcome>)> {
    let mut state = lock(state);
    let deadline = due(state.cooldown(trigger.generation)?);
    let outcome = confirmed.then(|| OfficeMaintenanceOutcome {
        generation: trigger.generation,
        mode: trigger.mode.into(),
        tokens,
        threshold: state.settings(trigger.mode).threshold,
        prompt: (trigger.mode == Mode::Compact && !state.prompt().is_empty())
            .then(|| state.prompt().to_vec().into()),
    });
    Some((deadline, outcome))
}

fn due(delay: u32) -> Instant {
    Instant::now() + Duration::from_millis(u64::from(delay))
}
