use super::OfficeSessionTerminal;
use crate::node::terminal_panes::observed_liveness;
use napi::{
    Result, Status,
    bindgen_prelude::{Env, Promise, PromiseRaw},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::session_terminal::{
    PaneEndObservation, PaneEndResult, PaneInspection, PaneInspectionResult,
};
use std::{future::Future, time::Duration};
use tokio::time::{sleep, timeout};

mod screen;
pub(super) use screen::ScreenReplies;
pub use screen::{OfficePaneScreenJoin, OfficePaneScreenRead, OfficePaneScreenStart};

#[napi]
pub struct OfficePaneInspection(PaneInspection);

#[napi]
pub struct OfficePaneEndObservation {
    observation: PaneEndObservation,
    wait_started: bool,
}

type ObservePaneEnd = ThreadsafeFunction<(), Promise<Option<bool>>, (), Status, false, true>;

#[napi]
impl OfficePaneEndObservation {
    #[napi]
    pub fn wait_for_exit<'env>(
        &mut self,
        env: &'env Env,
        budget_ms: u32,
        observe: ObservePaneEnd,
    ) -> Result<PromiseRaw<'env, bool>> {
        let started = std::mem::replace(&mut self.wait_started, true);
        env.spawn_future(async move {
            if started {
                return Ok(false);
            }
            wait_for_exit(Duration::from_millis(u64::from(budget_ms)), || async {
                observe.call_async_catch(()).await?.await
            })
            .await
        })
    }
}

async fn wait_for_exit<F: Future<Output = Result<Option<bool>>>>(
    budget: Duration,
    observe: impl Fn() -> F,
) -> Result<bool> {
    timeout(budget, async {
        loop {
            match observe().await? {
                Some(false) => sleep(Duration::from_millis(100)).await,
                Some(true) => return Ok(true),
                None => return Ok(false),
            }
        }
    })
    .await
    .unwrap_or(Ok(false))
}

#[napi(string_enum = "kebab-case")]
pub enum OfficePaneEndResult {
    Changed,
    Ended,
    NoExit,
}

impl From<OfficePaneEndResult> for PaneEndResult {
    fn from(result: OfficePaneEndResult) -> Self {
        match result {
            OfficePaneEndResult::Changed => Self::Changed,
            OfficePaneEndResult::Ended => Self::Ended,
            OfficePaneEndResult::NoExit => Self::NoExit,
        }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficePaneInspectionResult {
    OuterPaneResponsive,
    PaneObservationUnconfirmed,
    ViewerSubjectChanged,
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn begin_pane_inspection(&self, expected_pid: f64) -> Option<OfficePaneInspection> {
        self.terminal
            .begin_pane_inspection(expected_pid)
            .map(OfficePaneInspection)
    }

    #[napi]
    pub fn pane_inspection_current(&self, inspection: &OfficePaneInspection) -> bool {
        self.terminal.pane_inspection_current(&inspection.0)
    }

    #[napi]
    pub fn finish_pane_inspection(
        &self,
        inspection: &mut OfficePaneInspection,
        transport_current: bool,
        state: String,
        pid: Option<f64>,
    ) -> OfficePaneInspectionResult {
        let seen = observed_liveness(&state, pid);
        match self
            .terminal
            .finish_pane_inspection(&mut inspection.0, transport_current, seen)
        {
            PaneInspectionResult::Responsive => OfficePaneInspectionResult::OuterPaneResponsive,
            PaneInspectionResult::Unconfirmed => {
                OfficePaneInspectionResult::PaneObservationUnconfirmed
            }
            PaneInspectionResult::Changed => OfficePaneInspectionResult::ViewerSubjectChanged,
        }
    }

    #[napi]
    pub fn begin_pane_end_observation(&self) -> Option<OfficePaneEndObservation> {
        self.terminal
            .begin_pane_end_observation()
            .map(|observation| OfficePaneEndObservation {
                observation,
                wait_started: false,
            })
    }

    #[napi]
    pub fn pane_end_observation_current(&self, observation: &OfficePaneEndObservation) -> bool {
        self.terminal
            .pane_end_observation_current(&observation.observation)
    }

    #[napi]
    pub fn finish_pane_end_observation(
        &self,
        observation: &mut OfficePaneEndObservation,
        transport_current: bool,
        state: String,
    ) -> OfficePaneEndResult {
        match self.terminal.finish_pane_end_observation(
            &mut observation.observation,
            transport_current,
            observed_liveness(&state, None),
        ) {
            PaneEndResult::Changed => OfficePaneEndResult::Changed,
            PaneEndResult::Ended => OfficePaneEndResult::Ended,
            PaneEndResult::NoExit => OfficePaneEndResult::NoExit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[tokio::test(flavor = "current_thread")]
    async fn exit_wait_requires_positive_evidence_within_the_budget() {
        let budget = Duration::from_millis(5);
        assert!(
            wait_for_exit(budget, || ready(Ok(Some(true))))
                .await
                .unwrap()
        );
        assert!(!wait_for_exit(budget, || ready(Ok(None))).await.unwrap());
        assert!(!wait_for_exit(budget, pending).await.unwrap());
    }
}
