use super::super::deadline::Deadline;
use napi::{
    Status,
    bindgen_prelude::{Promise, spawn},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::limit_resume::{FOLLOWUP_DELAY_MS, LimitResume, ResumeStart};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{sync::watch, time::sleep};

pub(super) type State = Arc<Mutex<LimitResume>>;
type Dispatch =
    ThreadsafeFunction<OfficeResumeTurn, Promise<bool>, OfficeResumeTurn, Status, false, true>;
type Completed =
    ThreadsafeFunction<OfficeResumeReport, (), OfficeResumeReport, Status, false, true>;

pub(super) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
struct Attempt {
    state: State,
    generation: u32,
    deadline: Arc<Deadline>,
}

#[napi]
pub struct OfficeResumeAttempt(Option<Attempt>);

impl OfficeResumeAttempt {
    pub(super) fn start(
        state: State,
        generation: u32,
        delay: Duration,
    ) -> (watch::Sender<()>, Self) {
        let (cancel, deadline) = Deadline::start(delay);
        let attempt = Attempt {
            state,
            generation,
            deadline: Arc::new(deadline),
        };
        (cancel, Self(Some(attempt)))
    }
}

#[napi]
impl OfficeResumeAttempt {
    #[napi]
    pub fn listen(&mut self, dispatch: Dispatch, completed: Completed) {
        let Some(attempt) = self.0.take() else {
            return;
        };
        drop(spawn(async move {
            if attempt.deadline.wait().await {
                let deadline = Arc::clone(&attempt.deadline);
                deadline.while_live(attempt.run(dispatch, completed)).await;
            }
        }));
    }
}

enum Step {
    Dismiss(Arc<Mutex<Option<ResumeStart>>>),
    Continue,
}

/// Claim a command against the current resume attempt on the console thread.
#[napi]
pub struct OfficeResumeTurn {
    attempt: Attempt,
    step: Step,
}

#[napi]
impl OfficeResumeTurn {
    #[napi]
    pub fn command(&self, working: bool) -> Option<&'static str> {
        let mut state = lock(&self.attempt.state);
        if !self.attempt.deadline.active() {
            return None;
        }
        let generation = self.attempt.generation;
        match &self.step {
            Step::Dismiss(opened) => {
                let start = state.begin(generation, working)?;
                let command = matches!(start, ResumeStart::Dismiss).then_some("\x1b");
                *lock(opened) = Some(start);
                command
            }
            Step::Continue => state.finish(generation).then_some("continue\r"),
        }
    }

    #[napi]
    pub fn write_current(&self) -> bool {
        if !self.attempt.deadline.active() {
            return false;
        }
        let state = lock(&self.attempt.state);
        match self.step {
            Step::Dismiss(_) => state.dismissal_current(self.attempt.generation),
            Step::Continue => state.continue_current(self.attempt.generation),
        }
    }

    #[napi]
    pub fn retire(&self) {
        lock(&self.attempt.state).retire(self.attempt.generation);
    }
}

enum Outcome {
    Working,
    DismissUnconfirmed,
    Continue(bool),
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeResumeCancellation {
    Working,
    InputNotConfirmed,
}

#[napi(object, object_from_js = false)]
pub struct OfficeResumeEvent {
    pub attempt: Option<u32>,
    pub reason: Option<OfficeResumeCancellation>,
}

#[napi]
pub struct OfficeResumeReport {
    attempt: Attempt,
    outcome: Option<Outcome>,
}

#[napi]
impl OfficeResumeReport {
    #[napi]
    pub fn take(&mut self) -> Option<OfficeResumeEvent> {
        let outcome = self.outcome.take()?;
        let mut state = lock(&self.attempt.state);
        if !self.attempt.deadline.active() {
            return None;
        }
        let generation = self.attempt.generation;
        let (attempt, reason) = match outcome {
            Outcome::Working => (None, Some(OfficeResumeCancellation::Working)),
            Outcome::DismissUnconfirmed if state.abandon_dismissal(generation) => {
                (None, Some(OfficeResumeCancellation::InputNotConfirmed))
            }
            Outcome::DismissUnconfirmed => return None,
            Outcome::Continue(true) => (Some(state.settle(generation)?), None),
            Outcome::Continue(false) => {
                state.settle(generation)?;
                (None, Some(OfficeResumeCancellation::InputNotConfirmed))
            }
        };
        Some(OfficeResumeEvent { attempt, reason })
    }
}

impl Attempt {
    async fn run(self, dispatch: Dispatch, completed: Completed) {
        let opened = Arc::new(Mutex::new(None));
        let confirmed = self
            .dispatch(&dispatch, Step::Dismiss(Arc::clone(&opened)))
            .await;
        let start = lock(&opened).take();
        let outcome = match start {
            Some(ResumeStart::AlreadyWorking) => Outcome::Working,
            Some(ResumeStart::Dismiss) if !confirmed => Outcome::DismissUnconfirmed,
            Some(ResumeStart::Dismiss) => {
                let Some(sent) = self.follow_up(&dispatch).await else {
                    return;
                };
                Outcome::Continue(sent)
            }
            None => return,
        };
        let _ = completed
            .call_async_catch(OfficeResumeReport {
                attempt: self,
                outcome: Some(outcome),
            })
            .await;
    }

    async fn follow_up(&self, dispatch: &Dispatch) -> Option<bool> {
        if !lock(&self.state).dismissed(self.generation) {
            return None;
        }
        sleep(Duration::from_millis(u64::from(FOLLOWUP_DELAY_MS))).await;
        Some(self.dispatch(dispatch, Step::Continue).await)
    }

    async fn dispatch(&self, dispatch: &Dispatch, step: Step) -> bool {
        let turn = OfficeResumeTurn {
            attempt: self.clone(),
            step,
        };
        match dispatch.call_async_catch(turn).await {
            Ok(result) => result.await.unwrap_or(false),
            Err(_) => false,
        }
    }
}
