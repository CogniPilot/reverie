//! Node transport for the Rust metadata publication coordinator.
use super::main_state::OfficeMainStateProblem;
use napi::{Error, Result};
use napi_derive::napi;
use reverie_store::mux_metadata::queue::{Failure, Queue, RepairResult, Ticket, Transition};
use serde::Serialize;
use uuid::Builder;

#[napi(object)]
pub struct OfficeMuxWrite {
    pub ticket: String,
    pub json: String,
}

#[napi(object)]
pub struct OfficeMuxRetry {
    pub ticket: String,
    pub delay_ms: u32,
}

#[napi(object)]
pub struct OfficeMuxTransition {
    pub notice: Option<String>,
    pub diagnostic: Option<String>,
    pub retry: Option<OfficeMuxRetry>,
}

#[napi(object)]
pub struct OfficeMuxRepairResult {
    pub receipt: Option<String>,
    pub problem: Option<OfficeMainStateProblem>,
}

#[napi]
pub struct OfficeMuxPublication {
    queue: Queue,
    resource_id: String,
}

#[napi]
impl OfficeMuxPublication {
    #[napi(constructor)]
    pub fn new(file: String) -> Result<Self> {
        let seed = crate::random::<16>().map_err(|error| Error::from_reason(error.to_string()))?;
        Ok(Self {
            queue: Queue::new(Builder::from_random_bytes(seed).into_uuid()),
            resource_id: Queue::resource_id(&file),
        })
    }

    #[napi(getter)]
    pub fn resource_id(&self) -> String {
        self.resource_id.clone()
    }

    #[napi]
    pub fn status(&self) -> Result<String> {
        json(&self.queue.status())
    }

    #[napi]
    pub fn failure(&self) -> Option<OfficeMainStateProblem> {
        self.queue.failure().cloned().map(problem)
    }

    #[napi]
    pub fn request(&mut self, snapshot: Option<String>) -> Result<OfficeMuxTransition> {
        transition(self.queue.request(snapshot))
    }

    #[napi]
    pub fn next_write(&mut self) -> Option<OfficeMuxWrite> {
        self.queue.next_write().map(|write| OfficeMuxWrite {
            ticket: write.ticket.to_string(),
            json: write.json.to_string(),
        })
    }

    #[napi]
    pub fn settle(
        &mut self,
        key: String,
        failure: Option<OfficeMainStateProblem>,
    ) -> Result<OfficeMuxTransition> {
        transition(self.queue.settle(ticket(&key)?, failure.map(write_failure)))
    }

    #[napi]
    pub fn wake(&mut self, key: String) -> Result<bool> {
        Ok(self.queue.wake(ticket(&key)?))
    }

    #[napi]
    pub fn begin_repair(
        &mut self,
        writer: String,
        incident: String,
        admitted: bool,
    ) -> Result<String> {
        json(&self.queue.begin_repair(&writer, &incident, admitted))
    }

    #[napi]
    pub fn capture_repair(&mut self, key: String, admitted: bool) -> Result<bool> {
        Ok(self.queue.capture_repair(ticket(&key)?, admitted))
    }

    #[napi]
    pub fn prepare_repair(
        &mut self,
        key: String,
        snapshot: String,
        admitted: bool,
    ) -> Result<bool> {
        Ok(self.queue.prepare_repair(ticket(&key)?, snapshot, admitted))
    }

    #[napi]
    pub fn repair_current(&self, key: String, snapshot: String, admitted: bool) -> Result<bool> {
        Ok(self
            .queue
            .repair_current(ticket(&key)?, &snapshot, admitted))
    }

    #[napi]
    pub fn settle_repair(
        &mut self,
        key: String,
        confirmed: bool,
        refused: bool,
        failure: Option<OfficeMainStateProblem>,
    ) -> Result<OfficeMuxRepairResult> {
        let result = self.queue.settle_repair(
            ticket(&key)?,
            confirmed,
            refused,
            failure.map(write_failure),
        );
        let (receipt, problem) = match result {
            RepairResult::Reconciled(status) => (Some(json(&status)?), None),
            RepairResult::Changed => (None, None),
            RepairResult::Unconfirmed(failure) => (None, Some(problem(failure))),
        };
        Ok(OfficeMuxRepairResult { receipt, problem })
    }
}

fn json(wire: &impl Serialize) -> Result<String> {
    serde_json::to_string(wire)
        .map_err(|_| Error::from_reason("Mux metadata status could not be encoded"))
}

fn ticket(key: &str) -> Result<Ticket> {
    key.parse()
        .map_err(|_| Error::from_reason("Invalid mux metadata ticket"))
}

fn transition(result: Transition) -> Result<OfficeMuxTransition> {
    Ok(OfficeMuxTransition {
        notice: result.notice.as_ref().map(json).transpose()?,
        diagnostic: result.diagnostic.map(str::to_owned),
        retry: result.retry.map(|retry| OfficeMuxRetry {
            ticket: retry.ticket.to_string(),
            delay_ms: retry.delay_ms,
        }),
    })
}

fn write_failure(problem: OfficeMainStateProblem) -> Failure {
    Failure {
        code: problem.code,
        uncertain: problem.uncertain,
        cleanup: problem.cleanup,
    }
}

fn problem(failure: Failure) -> OfficeMainStateProblem {
    OfficeMainStateProblem {
        code: failure.code,
        uncertain: failure.uncertain,
        cleanup: failure.cleanup,
    }
}
