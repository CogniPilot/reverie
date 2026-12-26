//! Ordering, retry admission and repair receipts for one metadata writer.
use crate::StoreFault;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::{Builder, Uuid};

const FIRST_RETRY_MS: u32 = 1_000;
const MAX_RETRY_MS: u32 = 60_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Failure {
    pub code: String,
    pub uncertain: bool,
    pub cleanup: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    version: u8,
    writer_id: String,
    #[serde(flatten)]
    kind: StatusKind,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum StatusKind {
    NoHoldObserved,
    Retrying {
        retry_in_ms: u32,
    },
    Unconfirmed {
        incident_id: String,
        incident_ordinal: String,
    },
    Reconciled {
        repaired_incident_id: String,
        repaired_through: String,
    },
}

pub type Ticket = u64;

#[derive(Clone)]
pub struct Write {
    pub ticket: Ticket,
    pub json: Arc<str>,
}

#[derive(Clone, Copy)]
pub struct Retry {
    pub ticket: Ticket,
    pub delay_ms: u32,
}

#[derive(Default)]
pub struct Transition {
    pub notice: Option<Status>,
    pub diagnostic: Option<&'static str>,
    pub retry: Option<Retry>,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RepairAdmission {
    Reserved { ticket: String },
    Replayed { receipt: Status },
    Changed,
    Busy,
}

pub enum RepairResult {
    Reconciled(Status),
    Changed,
    Unconfirmed(Failure),
}

#[derive(Default)]
enum Phase {
    #[default]
    Open,
    Deferred {
        retry: Retry,
        failure: Failure,
    },
    Held(Hold),
}

struct Hold {
    id: String,
    failure: Failure,
    repair: Option<Repair>,
}

struct Repair {
    ticket: Ticket,
    step: RepairStep,
}

enum RepairStep {
    Reserved,
    Capturing(u64),
    Prepared { revision: u64, json: String },
}

pub struct Queue {
    writer: Uuid,
    revision: u64,
    ticket: Ticket,
    incident_ordinal: u64,
    pending: Option<Arc<str>>,
    active: Option<Write>,
    delay_ms: u32,
    phase: Phase,
    receipt: Option<Status>,
}

impl Queue {
    pub fn fresh() -> crate::error::Result<Self> {
        let id = crate::private_fs::random_uuid()?;
        let writer =
            Uuid::parse_str(&id).map_err(|_| crate::StoreError::Refused(StoreFault::Changed))?;
        Ok(Self::new(writer))
    }

    pub fn new(writer: Uuid) -> Self {
        Self {
            writer,
            revision: 0,
            ticket: 0,
            incident_ordinal: 0,
            pending: None,
            active: None,
            delay_ms: 0,
            phase: Phase::Open,
            receipt: None,
        }
    }

    /// The selector predates the native writer. Keep existing scoped grants valid.
    pub fn resource_id(file: &str) -> String {
        format!("mux-metadata:{:x}", Sha256::digest(file.as_bytes()))
    }

    pub fn status(&self) -> Status {
        let kind = match &self.phase {
            Phase::Held(hold) => StatusKind::Unconfirmed {
                incident_id: hold.id.clone(),
                incident_ordinal: self.incident_ordinal.to_string(),
            },
            Phase::Deferred { retry, .. } => StatusKind::Retrying {
                retry_in_ms: retry.delay_ms,
            },
            Phase::Open => {
                return self
                    .receipt
                    .clone()
                    .unwrap_or_else(|| self.view(StatusKind::NoHoldObserved));
            }
        };
        self.view(kind)
    }

    pub fn failure(&self) -> Option<&Failure> {
        match &self.phase {
            Phase::Held(hold) => Some(&hold.failure),
            Phase::Deferred { failure, .. } => Some(failure),
            Phase::Open => None,
        }
    }

    /// Capture the latest observation, including a failed capture's revision fence.
    pub fn request(&mut self, json: Option<String>) -> Transition {
        self.revision += 1;
        if let Some(json) = json {
            self.pending = Some(json.into());
            return Transition::default();
        }
        self.hold(Failure {
            code: "MUX_METADATA_SNAPSHOT".into(),
            uncertain: true,
            cleanup: Vec::new(),
        })
    }

    pub fn next_write(&mut self) -> Option<Write> {
        if self.active.is_some() || !matches!(self.phase, Phase::Open) {
            return None;
        }
        let json = self.pending.take()?;
        let write = Write {
            ticket: self.next_ticket(),
            json,
        };
        self.active = Some(write.clone());
        Some(write)
    }

    /// Settle only the original in-flight attempt. A lost or mismatched answer
    /// cannot claim the active slot or change retry eligibility.
    pub fn settle(&mut self, ticket: Ticket, failure: Option<Failure>) -> Transition {
        let Some(write) = self.active.take_if(|write| write.ticket == ticket) else {
            return Transition::default();
        };
        if !matches!(self.phase, Phase::Open) {
            return Transition::default();
        }
        match failure {
            Some(failure) if failure.uncertain => self.hold(failure),
            Some(failure) => self.defer(write, failure),
            None if self.delay_ms != 0 => {
                self.delay_ms = 0;
                self.notice("MUX_METADATA_PUBLICATION_RESUMED")
            }
            None => Transition::default(),
        }
    }

    pub fn wake(&mut self, ticket: Ticket) -> bool {
        if matches!(self.phase, Phase::Deferred { retry, .. } if retry.ticket == ticket) {
            self.phase = Phase::Open;
            return true;
        }
        false
    }

    pub fn begin_repair(
        &mut self,
        writer: &str,
        incident: &str,
        admitted: bool,
    ) -> RepairAdmission {
        if !admitted || writer != self.writer.to_string() {
            return RepairAdmission::Changed;
        }
        match &self.phase {
            Phase::Held(hold) if hold.id != incident => RepairAdmission::Changed,
            Phase::Held(hold) if hold.repair.is_some() => RepairAdmission::Busy,
            Phase::Held(_) => {
                self.reserve_current_repair()
                    .map_or(RepairAdmission::Changed, |ticket| {
                        RepairAdmission::Reserved {
                            ticket: ticket.to_string(),
                        }
                    })
            }
            _ => self.replay(incident),
        }
    }

    pub fn capture_repair(&mut self, ticket: Ticket, admitted: bool) -> bool {
        if !admitted || self.active.is_some() {
            return false;
        }
        let revision = self.revision;
        let Some(repair) = self.repair_mut(ticket) else {
            return false;
        };
        if !matches!(repair.step, RepairStep::Reserved) {
            return false;
        }
        repair.step = RepairStep::Capturing(revision);
        true
    }

    pub fn prepare_repair(&mut self, ticket: Ticket, json: String, admitted: bool) -> bool {
        let revision = self.revision;
        let Some(repair) = self.repair_mut(ticket) else {
            return false;
        };
        if !admitted
            || !matches!(repair.step, RepairStep::Capturing(captured) if captured == revision)
        {
            return false;
        }
        repair.step = RepairStep::Prepared { revision, json };
        true
    }

    pub fn repair_current(&self, ticket: Ticket, json: &str, admitted: bool) -> bool {
        admitted
            && matches!(self.repair_step(ticket), Some(RepairStep::Prepared { revision, json: saved })
            if *revision == self.revision && saved == json)
    }

    /// Release the exact reservation, preserving the held incident on every
    /// unsuccessful repair. A success still needs fresh post-write evidence.
    pub fn settle_repair(
        &mut self,
        ticket: Ticket,
        confirmed: bool,
        refused: bool,
        failure: Option<Failure>,
    ) -> RepairResult {
        let Phase::Held(hold) = &mut self.phase else {
            return RepairResult::Changed;
        };
        let Some(repair) = hold.repair.take_if(|repair| repair.ticket == ticket) else {
            return RepairResult::Changed;
        };
        if let Some(failure) = failure {
            if refused
                && !failure.uncertain
                && failure.code == StoreFault::Changed.code()
                && failure.cleanup.is_empty()
            {
                return RepairResult::Changed;
            }
            return RepairResult::Unconfirmed(failure);
        }
        let RepairStep::Prepared { revision, .. } = repair.step else {
            return RepairResult::Changed;
        };
        if !confirmed || revision != self.revision {
            return RepairResult::Unconfirmed(Failure {
                code: "MUX_METADATA_CHANGED_AFTER_PUBLICATION".into(),
                uncertain: true,
                cleanup: Vec::new(),
            });
        }
        let repaired_incident_id = hold.id.clone();
        let receipt = self.view(StatusKind::Reconciled {
            repaired_incident_id,
            repaired_through: self.incident_ordinal.to_string(),
        });
        self.receipt = Some(receipt.clone());
        self.pending = None;
        self.delay_ms = 0;
        self.phase = Phase::Open;
        RepairResult::Reconciled(receipt)
    }

    fn view(&self, kind: StatusKind) -> Status {
        Status {
            version: 1,
            writer_id: self.writer.to_string(),
            kind,
        }
    }

    fn notice(&self, diagnostic: &'static str) -> Transition {
        Transition {
            notice: Some(self.status()),
            diagnostic: Some(diagnostic),
            retry: None,
        }
    }

    fn hold(&mut self, failure: Failure) -> Transition {
        if matches!(self.phase, Phase::Held(_)) {
            return Transition::default();
        }
        self.incident_ordinal += 1;
        let id = incident_id(self.writer, self.incident_ordinal);
        self.phase = Phase::Held(Hold {
            id,
            failure,
            repair: None,
        });
        self.notice("MUX_METADATA_PUBLICATION_UNCONFIRMED")
    }

    fn defer(&mut self, write: Write, failure: Failure) -> Transition {
        self.pending.get_or_insert(write.json);
        let first = self.delay_ms == 0;
        self.delay_ms = (self.delay_ms * 2).clamp(FIRST_RETRY_MS, MAX_RETRY_MS);
        let retry = Retry {
            ticket: write.ticket,
            delay_ms: self.delay_ms,
        };
        self.phase = Phase::Deferred { retry, failure };
        let mut result = if first {
            self.notice("MUX_METADATA_PUBLICATION_DEFERRED")
        } else {
            Transition::default()
        };
        result.retry = Some(retry);
        result
    }

    fn next_ticket(&mut self) -> Ticket {
        self.ticket += 1;
        self.ticket
    }

    /// Reserve the held incident after a native caller has established its owner.
    pub fn reserve_current_repair(&mut self) -> Option<Ticket> {
        if !matches!(&self.phase, Phase::Held(hold) if hold.repair.is_none()) {
            return None;
        }
        let ticket = self.next_ticket();
        let Phase::Held(hold) = &mut self.phase else {
            return None;
        };
        hold.repair = Some(Repair {
            ticket,
            step: RepairStep::Reserved,
        });
        Some(ticket)
    }

    fn replay(&self, incident: &str) -> RepairAdmission {
        match &self.receipt {
            Some(
                receipt @ Status {
                    kind:
                        StatusKind::Reconciled {
                            repaired_incident_id,
                            ..
                        },
                    ..
                },
            ) if repaired_incident_id == incident => RepairAdmission::Replayed {
                receipt: receipt.clone(),
            },
            _ => RepairAdmission::Changed,
        }
    }

    fn repair_mut(&mut self, ticket: Ticket) -> Option<&mut Repair> {
        let Phase::Held(hold) = &mut self.phase else {
            return None;
        };
        hold.repair
            .as_mut()
            .filter(|repair| repair.ticket == ticket)
    }

    fn repair_step(&self, ticket: Ticket) -> Option<&RepairStep> {
        let Phase::Held(hold) = &self.phase else {
            return None;
        };
        Some(
            &hold
                .repair
                .as_ref()
                .filter(|repair| repair.ticket == ticket)?
                .step,
        )
    }
}

/// Writer identity is randomly seeded. An incident is a selector, so its
/// ordinal provides a new ID without drawing entropy on the failure path.
fn incident_id(writer: Uuid, ordinal: u64) -> String {
    let mut digest = Sha256::new();
    digest.update(writer.as_bytes());
    digest.update(ordinal.to_be_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest.finalize()[..16]);
    Builder::from_random_bytes(bytes).into_uuid().to_string()
}

#[cfg(test)]
mod tests;
