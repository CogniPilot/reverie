//! Project one fresh reservation from the exact checked journal revision.
//! The caller still owns current source, requester and history admission.
use super::{capacity::SettlementCapacity, docker::validate_cursor, parse_entries, status};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::plan_move::{MAX_JOURNAL_BYTES, Phase};
use std::collections::HashSet;

pub(super) const BUDGET: &str = "dockerSettlementBudget";
pub(super) const CURSOR: &str = "dockerReplacement";
const LIMIT: usize = MAX_JOURNAL_BYTES as usize;
const INVALID: &str = "Invalid Docker plan move reservation";
const EFFECTS: &str = "A fresh Docker reservation cannot contain effects";
const DUPLICATE: &str = "The employee already has an original plan reservation";

type Result<T> = std::result::Result<T, &'static str>;

pub(crate) struct Reservation {
    rows: Vec<Object>,
    new: Object,
    held: bool,
    capacity: SettlementCapacity,
}

pub(crate) struct ProjectedJournal {
    pub(crate) wire: String,
    pub(crate) row: String,
}

impl ProjectedJournal {
    pub(super) fn from_rows(rows: Vec<Object>, selected: usize) -> Option<Self> {
        let row = status::encode(&Value::Object(rows.get(selected)?.clone()));
        let wire = status::encode(&Value::Array(rows.into_iter().map(Value::Object).collect()));
        (wire.len() <= LIMIT).then_some(Self { wire, row })
    }
}

impl Reservation {
    pub(crate) fn read(
        installed: Option<&str>,
        candidate: &str,
        capacity: SettlementCapacity,
    ) -> Result<Self> {
        let mut new = fresh(candidate)?;
        normalize(&mut new, &capacity)?;
        let candidate_id = id(&new)?;
        let employee = new.get("employeeId");
        let rows = installed.map_or_else(|| Ok(Vec::new()), read_rows)?;
        let mut seen = HashSet::new();
        let mut held = false;
        for row in &rows {
            let key = id(row)?;
            if key == candidate_id {
                return Err(DUPLICATE);
            }
            if !seen.insert(key) {
                return Err(INVALID);
            }
            held |= row.get("employeeId") == employee && open(row)?;
        }
        Ok(Self {
            rows,
            new,
            held,
            capacity,
        })
    }

    pub(crate) fn requires_disjoint_admission(&self) -> bool {
        self.held
    }

    /// A None result is a capacity refusal before any journal effect.
    pub(crate) fn project(mut self) -> Result<Option<ProjectedJournal>> {
        if self.rows.len() >= 100 {
            return Ok(None);
        }
        for row in &mut self.rows {
            normalize(row, &self.capacity)?;
        }
        let selected = self.rows.len();
        self.rows.push(self.new);
        if !settlement_fits(&self.rows)? {
            return Ok(None);
        }
        Ok(ProjectedJournal::from_rows(self.rows, selected))
    }
}

pub fn wire_fits(wire: &str) -> Result<bool> {
    if wire.len() > LIMIT {
        return Ok(false);
    }
    settlement_fits(&read_rows(wire)?)
}

fn fresh(wire: &str) -> Result<Object> {
    if wire.len() > LIMIT {
        return Err(INVALID);
    }
    let Value::Object(row) = js_json::parse_unique(wire, 128).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    let cursor = status::object(row.get(CURSOR)).ok_or(EFFECTS)?;
    if !status::is_text(&row, "phase", "waiting") || cursor.len() != 4 {
        return Err(EFFECTS);
    }
    validate_cursor(cursor).map_err(|_| INVALID)?;
    status::validate_binding(&row, cursor).map_err(|_| INVALID)?;
    status::text(&row, "employeeId", 1, 100).map_err(|_| INVALID)?;
    Ok(row)
}

pub(super) fn read_rows(wire: &str) -> Result<Vec<Object>> {
    let wire = wire.strip_prefix('\u{feff}').unwrap_or(wire);
    parse_entries(wire)
        .map_err(|_| INVALID)?
        .into_iter()
        .map(|row| match row {
            Value::Object(row) => Ok(row),
            _ => Err(INVALID),
        })
        .collect()
}

fn id(row: &Object) -> Result<&[u16]> {
    status::text(row, "id", 1, 100).map_err(|_| INVALID)
}

fn open(row: &Object) -> Result<bool> {
    let units = status::text(row, "phase", 1, 17).map_err(|_| INVALID)?;
    let name = String::from_utf16(units).map_err(|_| INVALID)?;
    Ok(!matches!(
        name.parse::<Phase>()?,
        Phase::Completed | Phase::Failed
    ))
}

fn budget_bytes(row: &Object) -> Result<usize> {
    let budget = status::object(row.get(BUDGET)).ok_or(INVALID)?;
    let Some(Value::Number(bytes)) = budget.get("maxRecordBytes") else {
        return Err(INVALID);
    };
    if bytes.fract() != 0.0 || !(1.0..=f64::from(MAX_JOURNAL_BYTES)).contains(bytes) {
        return Err(INVALID);
    }
    Ok(*bytes as usize)
}

pub(super) fn normalize(row: &mut Object, capacity: &SettlementCapacity) -> Result<()> {
    let Some(bytes) = capacity.budget_record(row)? else {
        return Ok(());
    };
    if !(1..=MAX_JOURNAL_BYTES).contains(&bytes) {
        return Err(INVALID);
    }
    let budget = budget(bytes);
    if row.get(BUDGET).is_some() {
        row.set(BUDGET, budget);
    } else {
        // The canonical journal puts a newly derived budget immediately after its cursor.
        let mut canonical = Object::default();
        for (key, value) in row.entries() {
            canonical.insert(key.clone(), value.clone());
            if key.iter().copied().eq(CURSOR.encode_utf16()) {
                canonical.set(BUDGET, budget.clone());
            }
        }
        *row = canonical;
    }
    Ok(())
}

pub(super) fn budget(bytes: u32) -> Value {
    let mut budget = Object::default();
    budget.set("version", Value::Number(1.0));
    budget.set(
        "purpose",
        Value::String("docker-plan-settlement-budget-v1".encode_utf16().collect()),
    );
    budget.set("maxRecordBytes", Value::Number(f64::from(bytes)));
    Value::Object(budget)
}

pub(super) fn settlement_fits(rows: &[Object]) -> Result<bool> {
    let separators = 2 + rows.len().saturating_sub(1);
    let bytes = rows.iter().try_fold(separators, |total, row| {
        let size = if row.get(CURSOR).is_some() && open(row)? {
            budget_bytes(row)?
        } else {
            status::encode(&Value::Object(row.clone())).len()
        };
        Ok::<_, &'static str>(total + size)
    })?;
    Ok(bytes <= LIMIT)
}

#[cfg(test)]
mod tests;
