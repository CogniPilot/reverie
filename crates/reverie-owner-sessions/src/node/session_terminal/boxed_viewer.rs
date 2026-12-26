use super::{OfficePaneOperation, OfficeSessionTerminal};
use crate::node::terminal_panes::observed_liveness;
use napi::{
    Error, Result, Status,
    bindgen_prelude::{Env, PromiseRaw},
    threadsafe_function::ThreadsafeFunction,
    tokio::time::{Instant, sleep},
};
use napi_derive::napi;
use reverie_core::session_terminal::boxed_viewer::{BoxedViewerAction, BoxedViewerProof};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const CENSUS_WINDOW: Duration = Duration::from_secs(2);
const CENSUS_INTERVAL: Duration = Duration::from_millis(10);

type CensusRead = ThreadsafeFunction<(), bool, (), Status, false>;

#[napi]
pub struct OfficeBoxedViewerProof {
    proof: BoxedViewerProof,
    census_started: bool,
    census_confirmed: Arc<AtomicBool>,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeBoxedViewerAction {
    Attach,
    RespawnEnded,
}

#[napi]
impl OfficeBoxedViewerProof {
    #[napi]
    pub fn wait_for_census<'env>(
        &mut self,
        env: &'env Env,
        read: CensusRead,
    ) -> Result<PromiseRaw<'env, bool>> {
        if !self.proof.awaits_census() || self.census_started {
            return Err(Error::from_reason(
                "The boxed viewer is not awaiting a new census",
            ));
        }
        self.census_started = true;
        let confirmed = Arc::clone(&self.census_confirmed);
        let deadline = Instant::now() + CENSUS_WINDOW;
        env.spawn_future(observe_census(read, deadline, confirmed))
    }
}

async fn observe_census(
    read: CensusRead,
    deadline: Instant,
    confirmed: Arc<AtomicBool>,
) -> Result<bool> {
    loop {
        if read.call_async_catch(()).await? {
            confirmed.store(true, Ordering::Release);
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        sleep(CENSUS_INTERVAL).await;
    }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn begin_boxed_viewer_proof(
        &mut self,
        operation: &OfficePaneOperation,
        may_respawn: bool,
    ) -> Option<OfficeBoxedViewerProof> {
        let proof = self
            .terminal
            .begin_boxed_viewer_proof(&operation.operation, may_respawn)?;
        Some(OfficeBoxedViewerProof {
            proof,
            census_started: false,
            census_confirmed: Arc::new(AtomicBool::new(false)),
        })
    }

    #[napi]
    pub fn select_boxed_viewer_pane(
        &self,
        proof: &mut OfficeBoxedViewerProof,
        state: String,
        pid: Option<f64>,
    ) -> Option<OfficeBoxedViewerAction> {
        let seen = observed_liveness(&state, pid);
        Some(
            match self
                .terminal
                .select_boxed_viewer_pane(&mut proof.proof, seen)?
            {
                BoxedViewerAction::Attach => OfficeBoxedViewerAction::Attach,
                BoxedViewerAction::RespawnEnded => OfficeBoxedViewerAction::RespawnEnded,
            },
        )
    }

    #[napi]
    pub fn acknowledge_boxed_viewer_respawn(
        &self,
        proof: &mut OfficeBoxedViewerProof,
        pid: Option<f64>,
    ) -> bool {
        self.terminal
            .acknowledge_boxed_viewer_respawn(&mut proof.proof, pid)
    }

    #[napi]
    pub fn boxed_viewer_pane_matches(&self, proof: &OfficeBoxedViewerProof, pid: f64) -> bool {
        self.terminal.boxed_viewer_pane_matches(&proof.proof, pid)
    }

    #[napi]
    pub fn claim_boxed_viewer_attachment(
        &self,
        proof: &mut OfficeBoxedViewerProof,
        pid: f64,
    ) -> bool {
        self.terminal
            .claim_boxed_viewer_attachment(&mut proof.proof, pid)
    }

    #[napi]
    pub fn acknowledge_boxed_viewer_client(
        &self,
        proof: &mut OfficeBoxedViewerProof,
        pid: f64,
    ) -> bool {
        self.terminal
            .acknowledge_boxed_viewer_client(&mut proof.proof, pid)
    }

    #[napi]
    pub fn observe_boxed_viewer(
        &self,
        proof: &mut OfficeBoxedViewerProof,
        pid: Option<f64>,
        client_pid: f64,
    ) -> bool {
        proof.census_confirmed.load(Ordering::Acquire)
            && self
                .terminal
                .observe_boxed_viewer(&mut proof.proof, pid, client_pid)
    }

    #[napi]
    pub fn claim_boxed_viewer_publication(&self, proof: &mut OfficeBoxedViewerProof) -> bool {
        self.terminal
            .claim_boxed_viewer_publication(&mut proof.proof)
    }

    #[napi]
    pub fn finish_boxed_viewer_publication(
        &mut self,
        proof: &mut OfficeBoxedViewerProof,
        client_pid: f64,
    ) -> bool {
        self.terminal
            .finish_boxed_viewer_publication(&mut proof.proof, client_pid)
    }
}
