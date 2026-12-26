//! An agent in a laptop as the caller of a route every agent may read.
use super::{Admission, Preflight, Presented, Scope, Workers};
use hyper::HeaderMap;
use std::{path::Path, time::Duration};
use tokio::time::{sleep, timeout};

/// How long an agent's read waits for another worker request to release the runtime.
const PATIENCE: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(50);

/// A laptop's machine credential, admitted for one request.
pub(in crate::office_http) struct AgentProof(Presented, Admission);

impl AgentProof {
    /// The employee session the credential was issued to.
    pub(in crate::office_http) fn session(&self) -> &str {
        &self.1.request.binding().session_id
    }
}

pub(in crate::office_http) enum AgentRefusal {
    /// The credential is not one this Office issued to a current laptop.
    Denied,
    /// Another worker request holds the runtime.
    Busy,
    /// The Office restarted and has not yet reattached this laptop's terminal.
    Reconnecting,
}

impl Workers {
    /// Whether this Office runs its employees in laptops, where an agent must prove its machine.
    /// The console decides it by the selected backend alone, and refuses to start without it.
    pub(in crate::office_http) fn boxed(&self) -> bool {
        self.runtime.is_some() || std::env::var_os("REVERIE_RUNTIME_BACKEND").is_some()
    }

    pub(in crate::office_http) async fn agent_proof(
        &self,
        headers: &HeaderMap,
        scheme: &'static str,
    ) -> Result<AgentProof, AgentRefusal> {
        let waited = timeout(PATIENCE, async {
            loop {
                match self.admit_write(headers, scheme).await {
                    Err(Preflight::Busy) => sleep(RETRY).await,
                    settled => break settled,
                }
            }
        });
        match waited.await.unwrap_or(Err(Preflight::Busy)) {
            Ok((presented, admitted)) => Ok(AgentProof(presented, admitted)),
            Err(Preflight::Denied) => Err(AgentRefusal::Denied),
            Err(Preflight::Busy) => Err(AgentRefusal::Busy),
        }
    }

    /// Run `read` for the employee session behind the proof. Its answer is kept only when the
    /// same provider of that laptop was live before and after.
    pub(in crate::office_http) async fn agent_read<T: Send + 'static>(
        &self,
        proof: AgentProof,
        read: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, AgentRefusal> {
        let runtime = self.runtime.clone().ok_or(AgentRefusal::Denied)?;
        let permit = timeout(PATIENCE, self.slot.clone().acquire_owned())
            .await
            .map_err(|_| AgentRefusal::Busy)?
            .map_err(|_| AgentRefusal::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let runtime = runtime.lock().map_err(|_| AgentRefusal::Denied)?;
            let AgentProof(presented, admitted) = proof;
            let scope = Scope::new(&runtime, &presented, admitted);
            let Some((original, Some(_))) = scope.observe(|pane| scope.caller(pane)) else {
                return Err(lost(&scope));
            };
            let value = read();
            if scope.same_live_provider(&original) {
                Ok(value)
            } else {
                Err(AgentRefusal::Denied)
            }
        })
        .await
        .unwrap_or(Err(AgentRefusal::Denied))
    }
}

impl Workers {
    /// Run `work` in the data directory for the employee session behind the proof. `work` is
    /// given a question it may ask at any point: whether the same provider of that laptop is
    /// still live. It is answered yes once before `work` starts.
    pub(in crate::office_http) async fn agent_work<T: Send + 'static>(
        &self,
        proof: AgentProof,
        work: impl FnOnce(&Path, &dyn Fn() -> bool) -> T + Send + 'static,
    ) -> Result<T, AgentRefusal> {
        let runtime = self.runtime.clone().ok_or(AgentRefusal::Denied)?;
        let permit = timeout(PATIENCE, self.slot.clone().acquire_owned())
            .await
            .map_err(|_| AgentRefusal::Busy)?
            .map_err(|_| AgentRefusal::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let runtime = runtime.lock().map_err(|_| AgentRefusal::Denied)?;
            let AgentProof(presented, admitted) = proof;
            let scope = Scope::new(&runtime, &presented, admitted);
            let Some((original, Some(_))) = scope.observe(|pane| scope.caller(pane)) else {
                return Err(lost(&scope));
            };
            Ok(work(&runtime.root, &|| scope.same_live_provider(&original)))
        })
        .await
        .unwrap_or(Err(AgentRefusal::Denied))
    }
}

/// Why the laptop's live provider could not be read as the caller.
fn lost(scope: &Scope<'_>) -> AgentRefusal {
    if scope.current() {
        AgentRefusal::Reconnecting
    } else {
        AgentRefusal::Denied
    }
}
