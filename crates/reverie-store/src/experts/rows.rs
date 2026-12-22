//! Borrowed views of the hire and hire request rows of a checked state.
use super::check::same;
use reverie_contracts::js_json::{Object, Value};
use std::collections::HashMap;

pub(super) fn rows<'a>(state: &'a Object, key: &str) -> &'a [Value] {
    match state.get(key) {
        Some(Value::Array(rows)) => rows,
        _ => &[],
    }
}

pub(super) fn text<'a>(row: &'a Object, key: &str) -> Option<&'a [u16]> {
    match row.get(key) {
        Some(Value::String(units)) => Some(units),
        _ => None,
    }
}

fn number(row: &Object, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::Number(number)) => *number,
        _ => f64::NAN,
    }
}

fn object<'a>(row: &'a Object, key: &str) -> Option<&'a Object> {
    match row.get(key) {
        Some(Value::Object(object)) => Some(object),
        _ => None,
    }
}

/// A string as JavaScript tests it: an empty one is as absent as a missing one.
pub(super) fn truthy(text: Option<&[u16]>) -> Option<&[u16]> {
    text.filter(|units| !units.is_empty())
}

pub(super) struct Hire<'a> {
    pub(super) id: &'a [u16],
    pub(super) template: &'a [u16],
    pub(super) session: &'a [u16],
    pub(super) employee: &'a [u16],
    pub(super) owner: Option<&'a [u16]>,
    pub(super) by: &'a [u16],
    pub(super) reason: &'a [u16],
    pub(super) hired_at: f64,
    pub(super) status: &'a [u16],
    pub(super) request: Option<&'a [u16]>,
    pub(super) phase: &'a [u16],
    pub(super) generation: Option<f64>,
}

impl<'a> Hire<'a> {
    pub(super) fn of(value: &'a Value) -> Option<Self> {
        let Value::Object(row) = value else {
            return None;
        };
        let startup = object(row, "startup")?;
        Some(Self {
            id: text(row, "id")?,
            template: text(row, "templateId")?,
            session: text(row, "sessionId")?,
            employee: text(row, "employeeId")?,
            owner: text(row, "owner"),
            by: text(row, "by")?,
            reason: text(row, "reason")?,
            hired_at: number(row, "hiredAt"),
            status: text(row, "status")?,
            request: text(row, "requestId"),
            phase: text(startup, "phase")?,
            generation: startup
                .get("sessionGeneration")
                .map(|_| number(startup, "sessionGeneration")),
        })
    }

    pub(super) fn all(state: &'a Object) -> Vec<Self> {
        rows(state, "hires").iter().filter_map(Self::of).collect()
    }

    pub(super) fn active(&self) -> bool {
        same(self.status, "active")
    }

    pub(super) fn legacy(&self) -> bool {
        same(self.phase, "legacy")
    }
}

pub(super) struct Reservation<'a> {
    pub(super) at: f64,
    /// The session of a `session-bound` reservation. A `creation-issued` one has none.
    pub(super) session: Option<&'a [u16]>,
}

pub(super) struct Request<'a> {
    pub(super) id: &'a [u16],
    pub(super) owner: Option<&'a [u16]>,
    pub(super) template: &'a [u16],
    pub(super) digest: &'a [u16],
    pub(super) fields: &'a Value,
    pub(super) requested_by: &'a [u16],
    pub(super) status: &'a [u16],
    pub(super) hire: Option<&'a [u16]>,
    pub(super) reservation: Option<Reservation<'a>>,
}

impl<'a> Request<'a> {
    fn of(value: &'a Value) -> Option<Self> {
        let Value::Object(row) = value else {
            return None;
        };
        let reservation = object(row, "reservation").map(|reservation| Reservation {
            at: number(reservation, "at"),
            session: text(reservation, "phase")
                .filter(|phase| same(phase, "session-bound"))
                .and_then(|_| text(reservation, "sessionId")),
        });
        Some(Self {
            id: text(row, "id")?,
            owner: text(row, "owner"),
            template: text(row, "templateId")?,
            digest: text(row, "templateSha256")?,
            fields: row.get("fields")?,
            requested_by: text(row, "requestedBy")?,
            status: text(row, "status")?,
            hire: text(row, "hireId"),
            reservation,
        })
    }

    pub(super) fn all(state: &'a Object) -> Vec<Self> {
        rows(state, "hireRequests")
            .iter()
            .filter_map(Self::of)
            .collect()
    }

    pub(super) fn status_in(&self, statuses: &[&str]) -> bool {
        statuses.iter().any(|status| same(self.status, status))
    }
}

/// The first row with each id, as `Array.prototype.find` returns it.
pub(super) fn first_by_id<'r, T>(
    rows: &'r [T],
    id: impl Fn(&'r T) -> &'r [u16],
) -> HashMap<&'r [u16], &'r T> {
    let mut found = HashMap::new();
    for row in rows {
        found.entry(id(row)).or_insert(row);
    }
    found
}
