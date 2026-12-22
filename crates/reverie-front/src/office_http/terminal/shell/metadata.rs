//! Drive the shared publication queue from standalone native shell observations.
use super::{HELD, Office, Problem, Published, Reply, json_reply, office_socket_name};
use reverie_store::{
    StoreError,
    mux_metadata::{
        SavedMuxSessions, SavedPaneBinding,
        queue::{Failure, Queue, RepairResult, Write},
    },
};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Mutex, time::sleep};

pub(super) struct PublicationQueue {
    pub(super) queue: Queue,
    attempt: Option<String>,
}

impl PublicationQueue {
    fn issue(&mut self, attempt: &str, document: String) -> Result<Option<Write>, Problem> {
        if self.queue.failure().is_none() {
            self.attempt = Some(attempt.to_owned());
            self.queue.request(Some(document));
            return Ok(None);
        }
        if self.attempt.as_deref() != Some(attempt) {
            return Err(HELD);
        }
        let ticket = self.queue.reserve_current_repair().ok_or(HELD)?;
        let json: Arc<str> = document.into();
        if self.queue.capture_repair(ticket, true)
            && self.queue.prepare_repair(ticket, json.to_string(), true)
            && self.queue.repair_current(ticket, &json, true)
        {
            return Ok(Some(Write { ticket, json }));
        }
        self.queue.settle_repair(ticket, false, true, None);
        Err(HELD)
    }
}

impl Office {
    pub(super) async fn metadata_queue(&self) -> Result<&Mutex<PublicationQueue>, Problem> {
        self.terminals
            .shells
            .metadata
            .get_or_try_init(|| async {
                let queue = Queue::fresh().map_err(|_| HELD)?;
                Ok(Mutex::new(PublicationQueue {
                    queue,
                    attempt: None,
                }))
            })
            .await
    }

    pub(in crate::office_http) async fn mux_metadata_status(
        &self,
        token: Option<&str>,
    ) -> Result<Reply, Problem> {
        self.require_mux_owner(token).await?;
        let status = self.metadata_queue().await?.lock().await.queue.status();
        Ok(json_reply(
            200,
            &json!({"success":true,"data":{"muxMetadataPublication":status}}),
        ))
    }

    pub(super) async fn write_shell_metadata(
        &self,
        scope: &Published,
        token: Option<&str>,
    ) -> Result<SavedPaneBinding, Problem> {
        let queue = self.metadata_queue().await?;
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let document = scope
            .metadata
            .render(scope.pid, &scope.workspace, created_at)
            .map_err(|_| HELD)?;
        let repair = queue.lock().await.issue(scope.intent.attempt(), document)?;
        if let Some(write) = repair {
            let published = self.write_observation(scope, token, &write).await;
            let confirmed = published.is_ok()
                && scope.still_live().await
                && self.require_mux_owner(token).await.is_ok();
            let result = queue.lock().await.queue.settle_repair(
                write.ticket,
                confirmed,
                false,
                published.as_ref().err().cloned(),
            );
            return match result {
                RepairResult::Reconciled(_) => published.map_err(|_| HELD),
                _ => Err(HELD),
            };
        }
        loop {
            let write = queue.lock().await.queue.next_write().ok_or(HELD)?;
            let published = self.write_observation(scope, token, &write).await;
            let transition = queue
                .lock()
                .await
                .queue
                .settle(write.ticket, published.as_ref().err().cloned());
            let Some(retry) = transition.retry else {
                break published.map_err(|_| HELD);
            };
            sleep(Duration::from_millis(u64::from(retry.delay_ms))).await;
            if !queue.lock().await.queue.wake(retry.ticket) {
                return Err(HELD);
            }
        }
    }

    async fn write_observation(
        &self,
        scope: &Published,
        token: Option<&str>,
        write: &Write,
    ) -> Result<SavedPaneBinding, Failure> {
        if self.require_mux_owner(token).await.is_err()
            || scope.socket != office_socket_name()
            || !scope.still_live().await
        {
            return Err(failure("MUX_OBSERVATION_CHANGED", true));
        }
        let owner = self.input_owner.clone();
        let pending = scope.intent.clone();
        let session = scope.session.clone();
        let metadata = scope.metadata.clone();
        let json = write.json.clone();
        self.reader
            .read_from(move |root| {
                let unchanged = || owner.check(root).is_ok() && pending.current(root);
                let write = || {
                    metadata
                        .publish(root, json.as_bytes(), unchanged)
                        .map_err(store_failure)?;
                    SavedMuxSessions::read(root)
                        .ok()
                        .and_then(|saved| saved.pane_binding(&session))
                        .ok_or_else(|| failure("MUX_OBSERVATION_UNCONFIRMED", true))
                };
                Ok(write())
            })
            .await
            .map_err(|_| failure("MUX_OBSERVATION_UNCONFIRMED", true))?
    }
}

fn store_failure(error: StoreError) -> Failure {
    let code = error.code();
    failure(
        code,
        error.is_uncertain() || !matches!(code, "STORE_IO" | "STORE_LOCK_BUSY"),
    )
}

fn failure(code: &str, uncertain: bool) -> Failure {
    Failure {
        code: code.into(),
        uncertain,
        cleanup: Vec::new(),
    }
}
