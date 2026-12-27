use napi::{
    Status,
    bindgen_prelude::{Env, Promise, PromiseRaw},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_contracts::worker_control::{OwnerStopReply, owner_stop_settlement};
use reverie_store::owner_stop::{OwnerStop, OwnerStopJournal, valid_fence, valid_session};
use reverie_store::{StoreError, StoreFault};
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

type FenceObservation = ThreadsafeFunction<(), Promise<String>, (), Status, false, true>;

#[napi(string_enum = "kebab-case")]
pub enum OfficeOwnerStopReplyKind {
    Stopped,
    Refused,
    Unknown,
}

#[napi(object, object_from_js = false)]
pub struct OfficeOwnerStopReply {
    pub kind: OfficeOwnerStopReplyKind,
    pub message: Option<String>,
}

#[napi]
pub fn office_owner_stop_reply(
    wire: String,
    session_id: String,
    fence: String,
) -> OfficeOwnerStopReply {
    let (kind, message) = match OwnerStopReply::decode(&wire, &session_id, &fence) {
        OwnerStopReply::Stopped => (OfficeOwnerStopReplyKind::Stopped, None),
        OwnerStopReply::Refused(message) => (OfficeOwnerStopReplyKind::Refused, message),
        OwnerStopReply::Unknown => (OfficeOwnerStopReplyKind::Unknown, None),
    };
    OfficeOwnerStopReply { kind, message }
}

#[napi(object)]
pub struct OfficeStopRecord {
    pub session_id: String,
    pub fence: String,
    pub not_after: f64,
}

#[napi]
pub struct OfficeOwnerStops {
    journal: Arc<Mutex<OwnerStopJournal>>,
}

#[napi]
impl OfficeOwnerStops {
    #[napi(constructor)]
    pub fn new(path: String) -> Self {
        Self {
            journal: Arc::new(Mutex::new(OwnerStopJournal::new(path.into()))),
        }
    }

    #[napi]
    pub fn pending(&self, session_id: String) -> bool {
        lock(&self.journal).map_or(true, |journal| journal.pending(&session_id))
    }

    #[napi]
    pub fn records(&self) -> napi::Result<Vec<OfficeStopRecord>> {
        lock(&self.journal)?
            .records()
            .map_err(unavailable)
            .map(|records| {
                records
                    .into_iter()
                    .map(|(session_id, stop)| {
                        let (fence, not_after) = stop.map_or_else(
                            || (String::new(), 0.0),
                            |stop| (stop.fence().to_owned(), stop.not_after() as f64),
                        );
                        OfficeStopRecord {
                            session_id,
                            fence,
                            not_after,
                        }
                    })
                    .collect()
            })
    }

    #[napi]
    pub fn record(&self, session_id: String, fence: String, not_after: f64) -> napi::Result<()> {
        let stop = OwnerStop::new(fence, not_after)
            .filter(|_| valid_session(&session_id))
            .ok_or_else(|| napi::Error::from_reason("Invalid owner stop record"))?;
        lock(&self.journal)?
            .record(&session_id, &stop)
            .map_err(unavailable)
    }

    #[napi]
    pub fn clear(&self, session_id: String, fence: String) -> napi::Result<bool> {
        lock(&self.journal)?
            .clear(&session_id, &fence)
            .map_err(unavailable)
    }

    #[napi]
    pub fn settle<'env>(
        &self,
        env: &'env Env,
        session_id: String,
        fence: String,
        retry_ms: u32,
        observe: FenceObservation,
    ) -> napi::Result<PromiseRaw<'env, ()>> {
        let settlement = self.settlement(session_id, fence, retry_ms)?;
        env.spawn_future(settlement.drive(Confirmation::Pending(observe)))
    }

    /// Only for a known reply or a stop that was never sent. Clear now when
    /// possible so the same request can recover a dead pane. If the journal
    /// is unavailable, the original fence stays held and only local I/O retries.
    #[napi]
    pub fn finish_confirmed<'env>(
        &self,
        env: &'env Env,
        session_id: String,
        fence: String,
        retry_ms: u32,
    ) -> napi::Result<Option<PromiseRaw<'env, ()>>> {
        let settlement = self.settlement(session_id, fence, retry_ms)?;
        if let Step::Finished = settlement.advance(&Confirmation::Confirmed)? {
            return Ok(None);
        }
        env.spawn_future(settlement.drive(Confirmation::Confirmed))
            .map(Some)
    }
}

impl OfficeOwnerStops {
    fn settlement(
        &self,
        session_id: String,
        fence: String,
        retry_ms: u32,
    ) -> napi::Result<Settlement> {
        if !valid_session(&session_id) || !valid_fence(&fence) {
            return Err(napi::Error::from_reason("Invalid owner stop settlement"));
        }
        Ok(Settlement {
            journal: Arc::clone(&self.journal),
            session_id,
            fence,
            retry: Duration::from_millis(u64::from(retry_ms.max(1))),
        })
    }
}

struct Settlement {
    journal: Arc<Mutex<OwnerStopJournal>>,
    session_id: String,
    fence: String,
    retry: Duration,
}

enum Confirmation {
    Pending(FenceObservation),
    Confirmed,
}

enum Step<'a> {
    Observe(&'a FenceObservation),
    Retry,
    Finished,
}

impl Settlement {
    fn advance<'a>(&self, status: &'a Confirmation) -> napi::Result<Step<'a>> {
        let mut journal = lock(&self.journal)?;
        let current = journal.settlement_current(&self.session_id, &self.fence);
        match (current, status) {
            (Ok(false), _) => Ok(Step::Finished),
            (Err(_), _) => Ok(Step::Retry),
            (Ok(true), Confirmation::Pending(observe)) => Ok(Step::Observe(observe)),
            (Ok(true), Confirmation::Confirmed) => {
                match journal.clear(&self.session_id, &self.fence) {
                    Ok(true) => Ok(Step::Finished),
                    _ => Ok(Step::Retry),
                }
            }
        }
    }

    async fn drive(self, mut status: Confirmation) -> napi::Result<()> {
        loop {
            match self.advance(&status)? {
                Step::Finished => return Ok(()),
                Step::Observe(observe)
                    if observe_fence(observe, &self.session_id, &self.fence).await =>
                {
                    status = Confirmation::Confirmed;
                    continue;
                }
                Step::Observe(_) | Step::Retry => {}
            }
            napi::tokio::time::sleep(self.retry).await;
        }
    }
}

async fn observe_fence(observe: &FenceObservation, session_id: &str, fence: &str) -> bool {
    let Ok(reply) = observe.call_async_catch(()).await else {
        return false;
    };
    reply
        .await
        .is_ok_and(|wire| owner_stop_settlement(&wire, session_id, fence).is_some())
}

fn lock(journal: &Mutex<OwnerStopJournal>) -> napi::Result<MutexGuard<'_, OwnerStopJournal>> {
    journal
        .lock()
        .map_err(|_| napi::Error::from_reason("Owner stop journal is unavailable"))
}

fn unavailable(error: StoreError) -> napi::Error {
    let message = match error {
        StoreError::Refused(StoreFault::Changed) => "Owner stop record has changed or is unsettled",
        StoreError::CommitUncertain { .. } => "Owner stop record durability is unconfirmed",
        _ => "Owner stop records are unreadable or unavailable",
    };
    napi::Error::from_reason(format!("{message} ({})", error.code()))
}
