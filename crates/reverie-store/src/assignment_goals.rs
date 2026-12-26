//! Installed goal ownership records, separate from session and company state.
mod attempt;
mod reconcile;
mod record;
pub use attempt::{GoalAttempt, TypedGoal};
pub use reconcile::PendingGoal;
#[cfg(test)]
mod tests;

use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_document::{Document, Edit, Snapshot},
    private_fs::{Directory, Stamp, owned_stamp},
};
use reverie_contracts::js_json::{Object, Value, parse, stringify};
use std::{path::PathBuf, sync::Mutex, time::Duration};

const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const MAX_EMPLOYEES: usize = 512;
const MAX_BYTES: usize = 512 * 1024;
const PURPOSE: &str = "assignment-goals-v1";
const GOALS: Document<'static> = Document {
    name: "assignment-goals.json",
    lock: ".assignment-goals.lock",
    temporary: ".assignment-goal-",
    bound: MAX_BYTES,
    stamp: owned_stamp,
};

pub struct AssignmentGoals {
    location: Location,
}

enum Location {
    Installed {
        root: PathBuf,
        cached: Mutex<Option<Cached>>,
    },
    InMemory(Mutex<Object>),
}

struct Cached {
    stamp: Option<Stamp>,
    records: Object,
}

impl AssignmentGoals {
    pub fn new(root: Option<PathBuf>) -> Self {
        let location = root.map_or_else(
            || Location::InMemory(Mutex::default()),
            |root| Location::Installed {
                root,
                cached: Mutex::default(),
            },
        );
        Self { location }
    }

    /// Read the saved record using the installed UTF-16 JSON contract.
    pub fn get(&self, employee: &[u16]) -> Result<Option<String>> {
        Ok(self.get_value(employee)?.as_ref().map(encode_json))
    }

    fn get_value(&self, employee: &[u16]) -> Result<Option<Value>> {
        check_employee(employee)?;
        match &self.location {
            Location::InMemory(records) => Ok(records
                .lock()
                .map_err(|_| INVALID)?
                .get_units(employee)
                .cloned()),
            Location::Installed { root, cached } => {
                lookup(Directory::open_owner_writable(root)?, cached, employee)
            }
        }
    }

    /// Commit one employee's change under the document lock, keeping their peers intact.
    pub fn update(&self, employee: Vec<u16>, wire: Option<&str>) -> Result<()> {
        check_employee(&employee)?;
        let next = wire.map(record::parse).transpose()?;
        let change = |records: &mut Object| apply(records, employee, next);
        match &self.location {
            Location::InMemory(records) => {
                let mut records = records.lock().map_err(|_| INVALID)?;
                change(&mut records).map(|_| ())
            }
            Location::Installed { root, .. } => GOALS.update_from(
                Directory::open_owner_writable(root)?,
                Duration::from_millis(250),
                |snapshot| {
                    let mut records = read(snapshot)?;
                    if !change(&mut records)? {
                        return Ok(Edit::Confirm(()));
                    }
                    Ok(Edit::Replace(encode(records), ()))
                },
            ),
        }
    }
}

fn lookup(
    dir: Directory,
    cached: &Mutex<Option<Cached>>,
    employee: &[u16],
) -> Result<Option<Value>> {
    let result = (|| {
        let mut cached = cached.lock().map_err(|_| INVALID)?;
        let current = dir.stamp(GOALS.name)?;
        if let Some(hit) = cached.as_ref().filter(|hit| hit.stamp == current) {
            return Ok(hit.records.get_units(employee).cloned());
        }
        let snapshot = GOALS.load(&dir)?;
        let records = read(&snapshot)?;
        let selected = records.get_units(employee).cloned();
        *cached = Some(Cached {
            stamp: snapshot.stamp().cloned(),
            records,
        });
        Ok(selected)
    })();
    finalized(finalized(result, dir.check()), dir.close())
}

fn check_employee(employee: &[u16]) -> Result<()> {
    need((1..=100).contains(&employee.len()), StoreFault::PrivateFile)
}

fn read(snapshot: &Snapshot) -> Result<Object> {
    let Some(bytes) = snapshot.existing() else {
        return Ok(Object::default());
    };
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let Value::Object(mut doc) = parse(text, 16).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    let purpose = Value::String(PURPOSE.encode_utf16().collect());
    if doc.len() != 3
        || doc.get("version") != Some(&Value::Number(1.0))
        || doc.get("purpose") != Some(&purpose)
    {
        return Err(INVALID);
    }
    let Some(Value::Object(records)) = doc.remove_named("employees") else {
        return Err(INVALID);
    };
    for (employee, record) in records.entries() {
        check_employee(employee)?;
        record::check(record)?;
    }
    Ok(records)
}

fn apply(records: &mut Object, employee: Vec<u16>, next: Option<Value>) -> Result<bool> {
    let Some(next) = next else {
        return Ok(records.remove(&employee).is_some());
    };
    let previous = records.get_units(&employee);
    if previous == Some(&next) {
        return Ok(false);
    }
    need(
        previous.is_some() || records.len() < MAX_EMPLOYEES,
        StoreFault::StoreBound,
    )?;
    records.insert(employee, next);
    Ok(true)
}

fn encode(records: Object) -> Vec<u8> {
    let mut doc = Object::default();
    doc.set("version", Value::Number(1.0));
    doc.set("purpose", Value::String(PURPOSE.encode_utf16().collect()));
    doc.set("employees", Value::Object(records));
    encode_json(&Value::Object(doc)).into_bytes()
}

fn encode_json(value: &Value) -> String {
    let mut output = String::new();
    stringify(value, &mut output);
    output
}
