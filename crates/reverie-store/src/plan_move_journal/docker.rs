//! Edit the original Docker move cursor in a checked journal revision. The
//! installing actor still supplies all live authority and effect observations.
mod command;
mod evidence;

use super::{
    capacity::SettlementCapacity,
    reservation::{CURSOR, ProjectedJournal, normalize, read_rows, settlement_fits},
};
use command::Command;
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::plan_move::{MAX_JOURNAL_BYTES, Phase};
use std::collections::HashSet;

pub(super) use evidence::has_completed_target;
pub(super) use evidence::owned_containers;
pub use evidence::{containers, restored_compatible};

type Result<T> = std::result::Result<T, &'static str>;

const CURSOR_CHANGED: &str = "Original Docker plan move cursor changed";
const INVALID: &str = "Invalid Docker plan move journal edit";

pub(crate) struct Edit {
    rows: Vec<Object>,
    selected: usize,
    recovery_target: Option<String>,
}

impl Edit {
    pub(crate) fn read(wire: &str, id: &[u16], expected: &str, command: &str) -> Result<Self> {
        require((1..=100).contains(&id.len()), INVALID)?;
        let mut rows = read_rows(wire).map_err(|_| INVALID)?;
        let selected = selected(&rows, id)?;
        let row = &mut rows[selected];
        let cursor = row.get(CURSOR).ok_or(CURSOR_CHANGED)?;
        let phase = phase(row.get("phase")).ok_or(INVALID)?;
        require(
            !matches!(phase, Phase::Completed | Phase::Failed),
            "Terminal native plan history is immutable",
        )?;
        let expected = parse(expected)?;
        require(same_cursor(cursor, &expected), CURSOR_CHANGED)?;
        let expected = as_object(&expected)?;
        validate_cursor(expected)?;
        let decoded = parse(command)?;
        let command = Command::decode(as_object(&decoded)?)?;
        let recovery_target = if command.requires_released_target() {
            row.get("newSession")
                .map(|value| String::from_utf16(units(Some(value), 1, 100)?).map_err(|_| INVALID))
                .transpose()?
        } else {
            None
        };
        command.apply(row, expected, phase)?;
        order_changed_fields(row);
        Ok(Self {
            rows,
            selected,
            recovery_target,
        })
    }

    pub(crate) fn recovery_target(&self) -> Option<&str> {
        self.recovery_target.as_deref()
    }

    /// Settle the existing whole-document reserves from the checked revision.
    pub(crate) fn project(
        mut self,
        capacity: &SettlementCapacity,
    ) -> Result<Option<ProjectedJournal>> {
        for row in &mut self.rows {
            normalize(row, capacity)?;
        }
        if !settlement_fits(&self.rows)? {
            return Ok(None);
        }
        Ok(self.projection())
    }

    /// Owner abandonment can close historical recovery rows without requiring
    /// a usable launch reservation. The closure never changes another row.
    pub(crate) fn close(self) -> Result<ProjectedJournal> {
        let row = &self.rows[self.selected];
        require(
            is_text(row, "phase", "failed")
                && object(row, "dockerAbandonment")
                    .is_some_and(|receipt| is_text(receipt, "reason", "owner-abandoned")),
            INVALID,
        )?;
        self.projection()
            .ok_or("Plan move journal exceeds its bound")
    }

    fn projection(self) -> Option<ProjectedJournal> {
        ProjectedJournal::from_rows(self.rows, self.selected)
    }
}

fn order_changed_fields(row: &mut Object) {
    // Keep the installed paired codec's field order. An edit only inserts
    // these fields; the untouched data and nested cursor retain their order.
    let mut ordered = Object::default();
    move_fields(row, &mut ordered, &["dockerAbandonment"]);
    let source = [
        "sourceStopRequested",
        "sourceCleanupVerified",
        "restoredSource",
    ];
    let errors = ["error", "errorCode"];
    let mut source_fields = Object::default();
    let mut error_fields = Object::default();
    move_fields(row, &mut source_fields, &source);
    move_fields(row, &mut error_fields, &errors);
    for (key, value) in std::mem::take(row).into_entries() {
        if key.iter().copied().eq("requestDigest".encode_utf16()) {
            move_fields(&mut error_fields, &mut ordered, &errors);
        }
        let at = key.iter().copied().eq("at".encode_utf16());
        ordered.insert(key, value);
        if at {
            move_fields(&mut source_fields, &mut ordered, &source);
        }
    }
    move_fields(&mut source_fields, &mut ordered, &source);
    move_fields(&mut error_fields, &mut ordered, &errors);
    *row = ordered;
}

fn move_fields(from: &mut Object, to: &mut Object, names: &[&str]) {
    for name in names {
        if let Some(value) = from.remove_named(name) {
            to.set(name, value);
        }
    }
}

pub(super) fn validate_cursor(cursor: &Object) -> Result<()> {
    require(
        cursor.get("version") == Some(&Value::Number(1.0))
            && is_text(cursor, "purpose", "docker-plan-replacement-v1")
            && object(cursor, "seed").is_some(),
        INVALID,
    )?;
    command::checked_uuid(cursor.get("epoch"))?;
    Ok(())
}

fn selected(rows: &[Object], id: &[u16]) -> Result<usize> {
    let mut selected = None;
    let mut seen = HashSet::new();
    for (index, row) in rows.iter().enumerate() {
        let key = units(row.get("id"), 1, 100)?;
        require(seen.insert(key.to_vec()), INVALID)?;
        if key == id {
            selected = Some(index);
        }
    }
    selected.ok_or(CURSOR_CHANGED)
}

fn same_cursor(actual: &Value, expected: &Value) -> bool {
    // Match the canonical boxed-continuation digest's comparison of values,
    // preserving array order and treating object member order as immaterial.
    let mut left = String::new();
    let mut right = String::new();
    js_json::stringify_sorted(actual, &mut left);
    js_json::stringify_sorted(expected, &mut right);
    left == right
}

fn parse(wire: &str) -> Result<Value> {
    require(wire.len() <= MAX_JOURNAL_BYTES as usize, INVALID)?;
    js_json::parse_unique(wire, 128).map_err(|_| INVALID)
}

fn encode(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}

fn as_object(value: &Value) -> Result<&Object> {
    if let Value::Object(value) = value {
        Ok(value)
    } else {
        Err(INVALID)
    }
}

fn object<'a>(row: &'a Object, key: &str) -> Option<&'a Object> {
    row.get(key).and_then(|value| as_object(value).ok())
}

fn units(value: Option<&Value>, minimum: usize, maximum: usize) -> Result<&[u16]> {
    match value {
        Some(Value::String(value)) if (minimum..=maximum).contains(&value.len()) => Ok(value),
        _ => Err(INVALID),
    }
}

fn phase(value: Option<&Value>) -> Option<Phase> {
    String::from_utf16(units(value, 1, 17).ok()?)
        .ok()?
        .parse()
        .ok()
}

fn is_text(row: &Object, key: &str, expected: &str) -> bool {
    matches!(row.get(key), Some(Value::String(value)) if value.iter().copied().eq(expected.encode_utf16()))
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn require(condition: bool, message: &'static str) -> Result<()> {
    if condition { Ok(()) } else { Err(message) }
}

#[cfg(test)]
mod tests;
