//! Scope-bound observation and publication for the native Office.
mod candidate;
pub use candidate::{CandidateTarget, recorded_container};

use super::{
    docker::{owned_containers, validate_cursor},
    document, parse_entries,
    status::{FILE, cold_phase, encode, is_text, object, project, text, validate_binding},
};
use crate::{
    StoreError, StoreFault,
    error::{Result, need},
    plan_move_journal_lock::{
        JournalDraft, JournalPublication, PlanMoveJournalLock, ReservationError,
    },
    terminal_receipts::InputOwner,
};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::plan_move::{
    Phase,
    abandonment::{Key, Record},
};
use std::{collections::HashSet, path::Path};

const LOCK: &str = "plan-moves.json.lock";
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const CHANGED: StoreError = StoreError::Refused(StoreFault::Changed);

/// Original on-disk row, parsed once and bound to its owner and request.
#[derive(Clone)]
pub struct SavedMove {
    row: Object,
    key: Key,
    phase: Phase,
    request_digest: Option<String>,
    owner_abandoned: bool,
}

pub struct ClosureDraft {
    lock: PlanMoveJournalLock,
    draft: JournalDraft,
    closed: SavedMove,
}

pub struct PublishedClosure {
    write: JournalPublication,
    closed: SavedMove,
}

pub fn load(root: &Path, owner: &InputOwner, key: &Key) -> Result<Option<SavedMove>> {
    let directory = owner.directory_for(root)?;
    let snapshot = document(FILE, LOCK).load(directory)?;
    let saved = select(snapshot.existing(), key)?;
    need(
        directory.stamp(FILE)?.as_ref() == snapshot.stamp(),
        StoreFault::Changed,
    )?;
    owner.check(root)?;
    Ok(saved)
}

fn select(bytes: Option<&[u8]>, key: &Key) -> Result<Option<SavedMove>> {
    let Some(bytes) = bytes.filter(|_| key.owner.is_none()) else {
        return Ok(None);
    };
    let rows = parse_entries(std::str::from_utf8(bytes).map_err(|_| INVALID)?)?;
    let mut seen = HashSet::new();
    let mut result = None;
    for value in &rows {
        let row = object(Some(value)).ok_or(INVALID)?;
        let id = text(row, "id", 1, 100)?;
        need(seen.insert(id), StoreFault::PrivateFile)?;
        if id.iter().copied().eq(key.id.encode_utf16())
            && row.get("owner").is_none()
            && is_text(row, "employeeId", &key.employee)
        {
            result = Some(SavedMove::parse(row.clone(), key)?);
        }
    }
    Ok(result)
}

pub(super) fn abandonable(row: &Object) -> bool {
    ["recoveryAction", "recoveredAt", "restoredSource"]
        .into_iter()
        .all(|field| row.get(field).is_none())
}

impl SavedMove {
    fn parse(row: Object, key: &Key) -> Result<Self> {
        let phase = decoded(&row, "phase", 17)?.parse().map_err(|_| INVALID)?;
        if let Some(cursor) = cursor(&row)? {
            validate_binding(&row, cursor)?;
            validate_cursor(cursor).map_err(|_| INVALID)?;
        }
        let request_digest = row
            .get("requestDigest")
            .map(|_| decoded(&row, "requestDigest", 64))
            .transpose()?;
        let owner_abandoned = closed_abandonment(&row, phase)?.is_some();
        Ok(Self {
            row,
            key: Key {
                id: key.id.clone(),
                employee: key.employee.clone(),
                owner: None,
            },
            phase,
            request_digest,
            owner_abandoned,
        })
    }

    pub fn can_abandon(&self) -> bool {
        abandonable(&self.row)
    }

    pub fn record(&self) -> Record {
        Record {
            key: Key {
                id: self.key.id.clone(),
                employee: self.key.employee.clone(),
                owner: None,
            },
            request_digest: self.request_digest.clone(),
            phase: self.phase,
            docker: self.row.get("dockerReplacement").is_some(),
            resource: self.row.get("resourceIntent").is_some(),
            owner_abandoned: self.owner_abandoned,
        }
    }

    pub fn after_restart(&self, root: &Path) -> Result<Record> {
        let mut record = self.record();
        (record.phase, _) = cold_phase(
            &root.join(FILE),
            &self.row,
            text(&self.row, "id", 1, 100)?,
            self.phase,
        )?;
        Ok(record)
    }

    pub fn public_result(&self, root: &Path) -> Result<String> {
        need(self.owner_abandoned, StoreFault::Changed)?;
        project(&root.join(FILE), &self.row, text(&self.row, "id", 1, 100)?)
            .map(|view| encode(&Value::Object(view)))
    }

    pub fn require_current(&self, root: &Path, owner: &InputOwner) -> Result<()> {
        let current = load(root, owner, &self.key)?.ok_or(CHANGED)?;
        need(current.row == self.row, StoreFault::Changed)
    }

    /// Staging is pure until publish. It compares the full original row as well
    /// as using the journal's exact cursor, lock and file-revision checks.
    pub fn prepare(&self, root: &Path, owner: &InputOwner, at: u64) -> Result<ClosureDraft> {
        owner.check(root)?;
        need(self.can_abandon(), StoreFault::Changed)?;
        let mut lock = PlanMoveJournalLock::open(&root.join(FILE))?;
        need(lock.try_acquire()?, StoreFault::LockBusy)?;
        let revision = lock.read()?.load()?;
        let current = select(revision.wire().map(str::as_bytes), &self.key)?.ok_or(CHANGED)?;
        need(current.row == self.row, StoreFault::Changed)?;
        let cursor = cursor(&self.row)?.ok_or(CHANGED)?;
        let command = format!(r#"{{"kind":"abandon-owner","at":{at}}}"#);
        let draft = revision
            .edit_docker(
                text(&self.row, "id", 1, 100)?,
                &encode(&Value::Object(cursor.clone())),
                &command,
            )
            .map_err(|_| CHANGED)?
            .close()
            .map_err(|error| match error {
                ReservationError::Invalid(_) => CHANGED,
                ReservationError::Store(error) => error,
            })?;
        let closed = select(Some(draft.wire().as_bytes()), &self.key)?.ok_or(CHANGED)?;
        need(closed.owner_abandoned, StoreFault::Changed)?;
        Ok(ClosureDraft {
            lock,
            draft,
            closed,
        })
    }
}

impl ClosureDraft {
    /// Call under fresh actor authority. Confirmation can follow off the
    /// request's authorization lock; the original journal lock stays held.
    pub fn publish(self, root: &Path, owner: &InputOwner) -> Result<PublishedClosure> {
        owner.check(root)?;
        let write = self.draft.publish(&self.lock)?;
        if let Err(error) = self.lock.close() {
            let _ = write.confirm();
            return Err(StoreError::uncertain(error));
        }
        Ok(PublishedClosure {
            write,
            closed: self.closed,
        })
    }
}

impl PublishedClosure {
    pub fn confirm(self) -> Result<SavedMove> {
        self.write.confirm()?;
        Ok(self.closed)
    }
}

fn cursor(row: &Object) -> Result<Option<&Object>> {
    row.get("dockerReplacement")
        .map(|value| object(Some(value)).ok_or(INVALID))
        .transpose()
}

pub(super) fn closed_abandonment(row: &Object, phase: Phase) -> Result<Option<&Object>> {
    let Some(receipt) = object(row.get("dockerAbandonment"))
        .filter(|receipt| is_text(receipt, "reason", "owner-abandoned"))
    else {
        return Ok(None);
    };
    let expected = owned_containers(cursor(row)?.ok_or(INVALID)?).map_err(|_| INVALID)?;
    need(
        phase == Phase::Failed
            && receipt.len() == 4
            && matches!(receipt.get("at"), Some(Value::Number(at)) if at.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(at))
            && receipt.get("version") == Some(&Value::Number(1.0))
            && receipt.get("containers") == Some(&Value::Object(expected)),
        StoreFault::PrivateFile,
    )?;
    Ok(Some(receipt))
}

fn decoded(row: &Object, field: &str, bound: usize) -> Result<String> {
    String::from_utf16(text(row, field, 1, bound)?).map_err(|_| INVALID)
}

#[cfg(test)]
mod tests;
