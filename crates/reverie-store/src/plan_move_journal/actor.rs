//! Durable authorization evidence for each plan-move dispatch.
use super::{
    Installed,
    capacity::SettlementCapacity,
    docker::{has_completed_target, validate_cursor},
    parse_entries, read_snapshot, require_named,
    reservation::{BUDGET, CURSOR, budget},
    status::{is_text, object, text, validate_binding},
};
use crate::{
    StoreError, StoreFault,
    error::{Result, need},
};
use reverie_contracts::{
    docker_worker_selection::digest_value,
    js_json::{self, Object, Value},
};
use reverie_core::plan_move::{
    MAX_JOURNAL_BYTES, Phase,
    continuation::{Observation, Original, Target},
};
use std::{collections::HashMap, path::PathBuf};

const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const MISSING: &str = "Original Docker plan move is unavailable";
const TERMINAL: &str = "Terminal native plan history cannot dispatch";
const RESERVE: &str = "Native settlement reserve must be published before dispatch";
const CHANGED: &str = "Original Docker plan move actor is no longer current";

pub struct JournalActor {
    file: PathBuf,
    accepted: Option<Snapshot>,
    capacity: SettlementCapacity,
}

struct Snapshot {
    bytes: Vec<u8>,
    rows: HashMap<Vec<u16>, Record>,
}

struct Record {
    row: Object,
    checked_seed: Option<String>,
}

pub struct Currency<'a> {
    pub id: &'a [u16],
    pub epoch: &'a str,
    pub seed_digest: &'a str,
    pub read_completed: bool,
}

#[derive(Debug)]
pub enum CurrencyError<E> {
    Store(StoreError),
    Compatibility(E),
    Refused(&'static str),
}

impl JournalActor {
    pub fn new(file: PathBuf, capacity: SettlementCapacity) -> Self {
        Self {
            file,
            accepted: None,
            capacity,
        }
    }

    /// Always reopen and check file custody. The adapter's compatibility codec
    /// runs only when the bytes change. It cannot grant any dispatch credit.
    pub fn require_current<E>(
        &mut self,
        expected: Currency<'_>,
        validate: impl FnOnce(&str) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), CurrencyError<E>> {
        let Installed { bytes, stamp } = read_snapshot(&self.file)
            .map_err(CurrencyError::Store)?
            .ok_or(CurrencyError::Refused(MISSING))?;
        if self
            .accepted
            .as_ref()
            .is_none_or(|saved| saved.bytes != bytes)
        {
            let wire = std::str::from_utf8(&bytes).map_err(|_| CurrencyError::Store(INVALID))?;
            let wire = wire.strip_prefix('\u{feff}').unwrap_or(wire);
            validate(wire).map_err(CurrencyError::Compatibility)?;
            let rows = snapshot_rows(wire).map_err(CurrencyError::Store)?;
            self.accepted = Some(Snapshot { bytes, rows });
        }
        let record = self
            .accepted
            .as_mut()
            .and_then(|saved| saved.rows.get_mut(expected.id))
            .ok_or(CurrencyError::Refused(MISSING))?;
        record
            .require_current(&self.capacity, expected)
            .map_err(CurrencyError::Refused)?;
        require_named(&self.file, &stamp).map_err(CurrencyError::Store)
    }
}

fn snapshot_rows(wire: &str) -> Result<HashMap<Vec<u16>, Record>> {
    let mut rows = HashMap::new();
    for row in parse_entries(wire)? {
        let Value::Object(row) = row else {
            return Err(INVALID);
        };
        let id = text(&row, "id", 1, 100)?.to_vec();
        let record = Record {
            row,
            checked_seed: None,
        };
        if rows.insert(id, record).is_some() {
            return Err(INVALID);
        }
    }
    Ok(rows)
}

impl Record {
    fn require_current(
        &mut self,
        capacity: &SettlementCapacity,
        expected: Currency<'_>,
    ) -> std::result::Result<(), &'static str> {
        let cursor = object(self.row.get(CURSOR)).ok_or(MISSING)?;
        let phase = phase(&self.row).map_err(|_| MISSING)?;
        match phase {
            Phase::Completed if expected.read_completed && has_completed_target(cursor) => {}
            Phase::Completed | Phase::Failed => return Err(TERMINAL),
            _ => {}
        }
        if self.checked_seed.is_none() {
            let seed = checked_seed(&self.row, cursor).map_err(|_| MISSING)?;
            dispatch_issued(cursor).map_err(|_| MISSING)?;
            let bytes = capacity.budget_record(&self.row)?.ok_or(RESERVE)?;
            if self.row.get(BUDGET) != Some(&budget(bytes)) {
                return Err(RESERVE);
            }
            self.checked_seed = Some(digest_value(seed));
        }
        if !is_text(cursor, "epoch", expected.epoch)
            || self.checked_seed.as_deref() != Some(expected.seed_digest)
        {
            return Err(CHANGED);
        }
        Ok(())
    }
}

/// Project continuation evidence directly from the accepted row format.
pub fn continuation(wire: &str) -> Result<Observation> {
    if wire.len() > MAX_JOURNAL_BYTES as usize {
        return Err(StoreError::Refused(StoreFault::StoreBound));
    }
    let Value::Object(row) = js_json::parse_unique(wire, 128).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    let cursor = row
        .get(CURSOR)
        .map(|value| object(Some(value)).ok_or(INVALID))
        .transpose()?;
    let seed_digest = cursor
        .map(|cursor| checked_seed(&row, cursor).map(digest_value))
        .transpose()?;
    Ok(Observation {
        original: Original {
            id: decoded(&row, "id", 100)?,
            employee: decoded(&row, "employeeId", 100)?,
            owner: row
                .get("owner")
                .map(|_| text(&row, "owner", 0, 200).map(<[u16]>::to_vec))
                .transpose()?,
            from_account: decoded(&row, "fromAccount", 100)?,
            target: Target {
                old_session: decoded(&row, "oldSession", 100)?,
                new_session: optional(&row, "newSession", 100)?,
                account: decoded(&row, "toAccount", 100)?,
            },
            request_digest: optional(&row, "requestDigest", 64)?,
            seed_digest,
        },
        phase: phase(&row)?,
        dispatch_issued: cursor.map(dispatch_issued).transpose()?.unwrap_or(false),
    })
}

fn checked_seed<'a>(row: &Object, cursor: &'a Object) -> Result<&'a Value> {
    validate_cursor(cursor).map_err(|_| INVALID)?;
    validate_binding(row, cursor)?;
    cursor.get("seed").ok_or(INVALID)
}

pub(super) fn dispatch_issued(cursor: &Object) -> Result<bool> {
    let work = object(cursor.get("work")).filter(|work| {
        is_text(work, "phase", "provider-issued") || is_text(work, "phase", "ready")
    });
    let Some(receipt) = cursor.get("paidDispatch") else {
        need(
            work.is_none() && cursor.get("companyPublication").is_none(),
            StoreFault::PrivateFile,
        )?;
        return Ok(false);
    };
    let receipt = object(Some(receipt)).ok_or(INVALID)?;
    let target = object(cursor.get("seed"))
        .and_then(|seed| object(seed.get("target")))
        .ok_or(INVALID)?;
    let work = work.ok_or(INVALID)?;
    let destination = object(work.get("destination")).ok_or(INVALID)?;
    need(
        receipt.len() == 6
            && is_text(receipt, "phase", "issued")
            && text(receipt, "epoch", 36, 36)? == text(cursor, "epoch", 36, 36)?
            && text(receipt, "operationId", 36, 36)? == text(target, "operationId", 36, 36)?
            && text(receipt, "sessionId", 36, 36)? == text(target, "sessionId", 36, 36)?
            && text(receipt, "containerId", 64, 64)? == text(destination, "containerId", 64, 64)?
            && text(receipt, "recipeDigest", 64, 64)? == text(work, "sourceDigest", 64, 64)?,
        StoreFault::PrivateFile,
    )?;
    Ok(true)
}

fn phase(row: &Object) -> Result<Phase> {
    decoded(row, "phase", 17)?.parse().map_err(|_| INVALID)
}

fn decoded(row: &Object, field: &str, bound: usize) -> Result<String> {
    String::from_utf16(text(row, field, 1, bound)?).map_err(|_| INVALID)
}

fn optional(row: &Object, field: &str, bound: usize) -> Result<Option<String>> {
    row.get(field)
        .map(|_| decoded(row, field, bound))
        .transpose()
}

#[cfg(test)]
mod tests;
