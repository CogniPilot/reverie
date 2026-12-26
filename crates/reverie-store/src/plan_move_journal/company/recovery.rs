//! Scope an automatic provider recovery to the published target of one move.
use super::TargetCompletion;
use crate::{
    StoreError, StoreFault,
    error::{Result, need},
    plan_move_journal::{
        owner_abandonment::abandonable,
        parse_entries, read_installed,
        status::{FILE, cold_phase, encode, is_text, object, text, validate_binding},
    },
    plan_move_journal_lock::PlanMoveJournalLock,
};
use reverie_contracts::{
    docker_worker_selection::digest_value,
    js_json::{Object, Value},
};
use reverie_core::plan_move::Phase;
use std::{collections::HashSet, path::Path};

const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);

/// Proof that the original paid target is published and still owns its move.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HeldTargetScope {
    session: String,
    digest: String,
}

impl HeldTargetScope {
    pub(crate) fn matches_session(&self, session: &str) -> bool {
        self.session == session
    }

    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }
}

/// Serialize a provider recovery effect with any change to the owning move,
/// including a move that would take an installed worker out of its scope.
pub fn lock_provider_recovery(root: &Path) -> Result<Option<PlanMoveJournalLock>> {
    let mut lock = PlanMoveJournalLock::open(&root.join(FILE))?;
    if lock.try_acquire()? {
        Ok(Some(lock))
    } else {
        Ok(None)
    }
}

pub(crate) fn held_target_scope(
    root: &Path,
    employee: &str,
    session: &str,
    company: &str,
    saved: &str,
) -> Result<Option<HeldTargetScope>> {
    let file = root.join(FILE);
    let Some(bytes) = read_installed(&file)? else {
        return Ok(None);
    };
    let rows = parse_entries(std::str::from_utf8(&bytes).map_err(|_| INVALID)?)?;
    let Some(row) = active_row(&file, &rows, employee)? else {
        return Ok(None);
    };
    if row.get("owner").is_some() || !is_text(row, "newSession", session) || !abandonable(row) {
        return Ok(None);
    }
    let Some(cursor) = object(row.get("dockerReplacement")) else {
        return Ok(None);
    };
    validate_binding(row, cursor)?;
    let checked =
        TargetCompletion::open(&encode(&Value::Object(cursor.clone()))).map_err(|_| INVALID)?;
    if checked.require_held_claude(company, saved).is_err() {
        return Ok(None);
    }
    let mut scope = Object::default();
    for field in ["seed", "epoch", "paidDispatch", "companyPublication"] {
        scope.set(field, cursor.get(field).ok_or(INVALID)?.clone());
    }
    Ok(Some(HeldTargetScope {
        session: session.to_owned(),
        digest: digest_value(&Value::Object(scope)),
    }))
}

fn active_row<'a>(file: &Path, rows: &'a [Value], employee: &str) -> Result<Option<&'a Object>> {
    let mut seen = HashSet::new();
    let mut active = None;
    for row in rows {
        let row = object(Some(row)).ok_or(INVALID)?;
        let id = text(row, "id", 1, 100)?;
        need(seen.insert(id), StoreFault::PrivateFile)?;
        if !is_text(row, "employeeId", employee) {
            continue;
        }
        let name = String::from_utf16(text(row, "phase", 1, 17)?).map_err(|_| INVALID)?;
        let phase: Phase = name.parse().map_err(|_| INVALID)?;
        if still_active(file, row, id, phase)? {
            need(active.replace((row, phase)).is_none(), StoreFault::Changed)?;
        }
    }
    Ok(active.and_then(|(row, phase)| {
        matches!(phase, Phase::Checking | Phase::RecoveryRequired).then_some(row)
    }))
}

fn still_active(file: &Path, row: &Object, id: &[u16], phase: Phase) -> Result<bool> {
    if !matches!(phase, Phase::Completed | Phase::Failed) {
        return Ok(true);
    }
    let (phase, _) = cold_phase(file, row, id, phase)?;
    Ok(!matches!(phase, Phase::Completed | Phase::Failed))
}
