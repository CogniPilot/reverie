//! Retain live recovery work and each employee's latest settled move. The
//! original flock stays held from selection through both publications.
use super::{JournalRevision, PlanMoveJournalLock, history::can_archive};
use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    plan_move_journal::parse_entries,
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::plan_move::{
    Phase,
    activity::{Activity, Lease},
};
use std::collections::{HashMap, HashSet};

const ARCHIVE_AT: usize = 80;
const RETAIN: usize = 60;
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);

pub fn retention_needed(count: usize) -> bool {
    count >= ARCHIVE_AT
}

pub struct RetentionObservation {
    pub id: Vec<u16>,
    pub phase: Phase,
}

pub struct JournalRetention {
    lock: PlanMoveJournalLock,
    activity: Activity,
    observed: Vec<RetentionObservation>,
}

impl PlanMoveJournalLock {
    pub fn retention(
        &self,
        activity: Activity,
        observed: Vec<RetentionObservation>,
    ) -> Result<JournalRetention> {
        need(observed.len() <= 100, StoreFault::StoreBound)?;
        Ok(JournalRetention {
            lock: self.duplicate()?,
            activity,
            observed,
        })
    }
}

impl JournalRetention {
    pub fn run(self) -> Result<Vec<Vec<u16>>> {
        let result = self.archive();
        finalized(result, self.lock.close())
    }

    fn archive(&self) -> Result<Vec<Vec<u16>>> {
        let revision = self.lock.read()?.load()?;
        let Some(wire) = revision.wire() else {
            return Ok(Vec::new());
        };
        let wire = wire.strip_prefix('\u{feff}').unwrap_or(wire);
        let values = parse_entries(wire)?;
        if !retention_needed(values.len()) {
            return Ok(Vec::new());
        }
        let phases = self.phases()?;
        let rows = rows(&values, &phases)?;
        let batch = self.reserve(&rows);
        if batch.ids.is_empty() {
            return Ok(Vec::new());
        }
        self.publish(revision, values, batch)
    }

    fn phases(&self) -> Result<HashMap<&[u16], Phase>> {
        let phases: HashMap<_, _> = self
            .observed
            .iter()
            .map(|seen| (seen.id.as_slice(), seen.phase))
            .collect();
        need(phases.len() == self.observed.len(), StoreFault::PrivateFile)?;
        Ok(phases)
    }

    fn reserve(&self, rows: &[Row<'_>]) -> Batch {
        let latest = latest_settled(rows);
        let mut candidates: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(position, row)| row.eligible && latest.get(row.employee) != Some(position))
            .map(|(_, row)| row)
            .collect();
        candidates.sort_by(|a, b| a.at.total_cmp(&b.at));
        let selected = candidates
            .into_iter()
            .filter_map(|row| {
                self.activity
                    .reserve(
                        String::from_utf16_lossy(row.id),
                        String::from_utf16_lossy(row.employee),
                        false,
                    )
                    .map(|lease| (row.id.to_vec(), lease))
            })
            .take(rows.len() - RETAIN);
        let (ids, leases) = selected.unzip();
        Batch {
            ids,
            _leases: leases,
        }
    }

    fn publish(
        &self,
        revision: JournalRevision,
        values: Vec<Value>,
        batch: Batch,
    ) -> Result<Vec<Vec<u16>>> {
        let retained = retain(values, &batch.ids);
        let draft = revision.write(retained).prepare()?;
        let archived = revision.archive(&self.lock, batch.ids.clone())?.append()?;
        need(archived.len() == batch.ids.len(), StoreFault::Changed)?;
        draft.publish(&self.lock)?.confirm()?;
        Ok(archived)
    }
}

struct Batch {
    ids: Vec<Vec<u16>>,
    _leases: Vec<Lease>,
}

struct Row<'a> {
    id: &'a [u16],
    employee: &'a [u16],
    at: f64,
    newest_candidate: bool,
    eligible: bool,
}

fn rows<'a>(values: &'a [Value], phases: &HashMap<&[u16], Phase>) -> Result<Vec<Row<'a>>> {
    let rows: Vec<_> = values
        .iter()
        .map(|value| row(value, phases))
        .collect::<Result<_>>()?;
    let unique: HashSet<_> = rows.iter().map(|row| row.id).collect();
    need(unique.len() == rows.len(), StoreFault::PrivateFile)?;
    Ok(rows)
}

fn row<'a>(value: &'a Value, phases: &HashMap<&[u16], Phase>) -> Result<Row<'a>> {
    let Value::Object(object) = value else {
        return Err(INVALID);
    };
    let id = text(object, "id")?;
    let employee = text(object, "employeeId")?;
    let phase = String::from_utf16(text(object, "phase")?)
        .map_err(|_| INVALID)?
        .parse::<Phase>()
        .map_err(|_| INVALID)?;
    let Some(Value::Number(at)) = object
        .get("at")
        .filter(|value| matches!(value, Value::Number(at) if at.is_finite() && *at >= 0.0))
    else {
        return Err(INVALID);
    };
    let current = phases.get(id).copied();
    let settled = terminal(phase);
    Ok(Row {
        id,
        employee,
        at: *at,
        newest_candidate: settled && current.is_none_or(terminal),
        eligible: settled && current == Some(phase) && can_archive(object),
    })
}

fn text<'a>(row: &'a Object, field: &str) -> Result<&'a [u16]> {
    match row.get(field) {
        Some(Value::String(text)) if !text.is_empty() => Ok(text),
        _ => Err(INVALID),
    }
}

fn terminal(phase: Phase) -> bool {
    matches!(phase, Phase::Completed | Phase::Failed)
}

fn latest_settled<'a>(rows: &[Row<'a>]) -> HashMap<&'a [u16], usize> {
    let mut latest = HashMap::new();
    for (index, row) in rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.newest_candidate)
    {
        if latest
            .get(row.employee)
            .is_none_or(|&previous: &usize| rows[previous].at <= row.at)
        {
            latest.insert(row.employee, index);
        }
    }
    latest
}

fn retain(values: Vec<Value>, ids: &[Vec<u16>]) -> String {
    let ids: HashSet<&[u16]> = ids.iter().map(Vec::as_slice).collect();
    let retained = values.into_iter().filter(|value| {
        !matches!(value, Value::Object(row) if matches!(row.get("id"), Some(Value::String(id)) if ids.contains(id.as_slice())))
    }).collect();
    let mut wire = String::new();
    js_json::stringify(&Value::Array(retained), &mut wire);
    wire
}
