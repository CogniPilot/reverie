//! Paired Office transport for reads of one already-admitted source.
use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_host::plan_source_observation::{
    CommandRead, EngineSourceError, Failure, ProofCheck, ProtectedObservation, SourceCapture,
    local_viewer_exited, proof_check,
};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

#[napi]
pub struct OfficePlanSourceCapture(SourceCapture);

#[napi]
pub struct OfficePlanSourceProof(ProtectedObservation);

#[napi(object, object_from_js = false)]
pub struct OfficePlanProofCheck {
    pub current: bool,
    pub expired_age_ms: Option<f64>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanSourceRead {
    pub action: &'static str,
    pub arguments: Vec<String>,
}

type InstalledRead = ThreadsafeFunction<
    OfficePlanSourceRead,
    Promise<Option<String>>,
    OfficePlanSourceRead,
    Status,
    false,
>;
type ViewerExitObservation = ThreadsafeFunction<(), Promise<bool>, (), Status, false, true>;

#[napi]
pub fn office_local_plan_viewer_exited(pid: Option<f64>) -> Result<bool> {
    local_viewer_exited(pid).map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn office_await_plan_source_viewer_exit(observe: ViewerExitObservation) -> Result<bool> {
    await_exit(Duration::from_secs(2), || async {
        observe.call_async_catch(()).await?.await
    })
    .await
}

async fn await_exit<F: Future<Output = Result<bool>>>(
    budget: Duration,
    observe: impl Fn() -> F,
) -> Result<bool> {
    timeout(budget, async {
        loop {
            if observe().await? {
                return Ok(true);
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or(Ok(false))
}

#[napi]
impl OfficePlanSourceCapture {
    #[napi(factory)]
    pub fn bind(row: String, binding: String, deployment: String, box_id: String) -> Result<Self> {
        SourceCapture::new(row, binding, &deployment, box_id)
            .map(Self)
            .ok_or_else(refused)
    }

    #[napi]
    pub fn matches(&self, row: String, binding: String) -> bool {
        self.0.matches(&row, &binding)
    }

    #[napi]
    pub async fn observe(
        &self,
        force: bool,
        started: f64,
        read: InstalledRead,
    ) -> Result<OfficePlanSourceProof> {
        let read = Arc::new(read);
        self.0
            .observe(force, started, |command, arguments| {
                let read = read.clone();
                async move { effect(&read, command, arguments).await }
            })
            .await
            .map(OfficePlanSourceProof)
            .map_err(observation_error)
    }
}

#[napi]
impl OfficePlanSourceProof {
    #[napi]
    pub fn wire(&self) -> Result<String> {
        serde_json::to_string(self.0.observation()).map_err(|_| refused())
    }

    #[napi]
    pub fn check(&mut self, row: String, binding: String, now: f64) -> OfficePlanProofCheck {
        let check = self.0.check(&row, &binding, now);
        OfficePlanProofCheck {
            current: matches!(check, ProofCheck::Current),
            expired_age_ms: match check {
                ProofCheck::Expired(age) => Some(age.floor().min(9_007_199_254_740_991.0)),
                _ => None,
            },
        }
    }

    #[napi]
    pub fn revoke(&mut self) {
        self.0.revoke();
    }

    #[napi]
    pub fn revoked(&self) -> bool {
        self.0.revoked()
    }
}

#[napi]
pub fn office_plan_evidence_fresh(started: f64, now: f64) -> bool {
    matches!(proof_check(started, now), ProofCheck::Current)
}

async fn effect(
    read: &InstalledRead,
    command: CommandRead,
    arguments: Vec<String>,
) -> Result<Option<String>> {
    read.call_async_catch(source_read(command, arguments)?)
        .await?
        .await
}

pub(super) fn source_read(
    command: CommandRead,
    arguments: Vec<String>,
) -> Result<OfficePlanSourceRead> {
    let action = match command {
        CommandRead::Image => return Err(refused()),
        CommandRead::Inspect => "inspect",
        CommandRead::WorkerClient => "worker-client",
        CommandRead::NativeInit => "native-init",
        CommandRead::Provider => "provider",
    };
    Ok(OfficePlanSourceRead { action, arguments })
}

fn observation_error(failure: Failure<EngineSourceError<Error>>) -> Error {
    match failure {
        Failure::Refused | Failure::Effect(EngineSourceError::Inspection) => refused(),
        Failure::Client(error) => Error::from_reason(error.to_string()),
        Failure::Effect(EngineSourceError::Read(error)) => error,
        Failure::Effect(EngineSourceError::UnsupportedProbe) => {
            Error::from_reason("DOCKER_PLAN_INIT_PROBE_UNSUPPORTED")
        }
    }
}

fn refused() -> Error {
    Error::from_reason("DOCKER_PLAN_SOURCE_UNCONFIRMED")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_exit_needs_an_observation_within_the_budget() {
        let budget = Duration::from_secs(1);
        assert!(await_exit(budget, || ready(Ok(true))).await.unwrap());
        assert!(!await_exit(Duration::from_millis(1), pending).await.unwrap());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_exit_preserves_original_refusal() {
        let error = await_exit(Duration::from_secs(1), || {
            ready(Err(Error::from_reason("Original viewer changed")))
        })
        .await
        .unwrap_err();
        assert_eq!(error.reason, "Original viewer changed");
    }
}
