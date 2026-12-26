//! Load the private journal and inspect its receipts on the same native worker.
use super::{document, parse_entries};
use crate::{
    StoreFault,
    error::{StoreError, finalized, need},
    plan_recovery_receipts::{self, Failure, JournalReceiptReader},
    private_fs::Directory,
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::plan_move::{Phase, startup};
use std::{collections::HashSet, io::ErrorKind, path::Path};

type Result<T> = std::result::Result<T, Failure>;
const INVALID: Failure = Failure::Invalid("Invalid private move journal");
const SNAPSHOT_ATTEMPTS: usize = 4;

// The field order used by the existing adoption writer defines its legacy
// receipt bytes. Values and nested object order are left untouched.
const ADOPTION_ORDER: &[&str] = &[
    "dockerAbandonment",
    "dockerReplacement",
    "dockerSettlementBudget",
    "id",
    "owner",
    "employeeId",
    "name",
    "oldSession",
    "newSession",
    "fromAccount",
    "toAccount",
    "phase",
    "at",
    "sourceStopRequested",
    "sourceCleanupVerified",
    "restoredSource",
    "recoveryAction",
    "recoveredAt",
    "error",
    "errorCode",
    "requestDigest",
    "purpose",
    "runtimeDigest",
    "resourceIntent",
    "resourceOwnerScope",
    "resourcePhase",
];

pub struct StartupJournal {
    pub wire: String,
    pub changes: Vec<StartupChange>,
}

pub struct StartupChange {
    pub index: u32,
    pub phase: Phase,
    pub reason: Option<&'static str>,
}

pub fn load(file: &Path) -> Result<StartupJournal> {
    let file = std::path::absolute(file).map_err(StoreError::io)?;
    let leaf = file
        .file_name()
        .and_then(|leaf| leaf.to_str())
        .ok_or(INVALID)?;
    let directory = match Directory::open_owner_writable(file.parent().ok_or(INVALID)?) {
        Ok(directory) => directory,
        Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Ok(empty());
        }
        Err(error) => return Err(error.into()),
    };
    let result = load_stable(&directory, leaf);
    finalized(directory.check(), directory.close())?;
    result
}

fn load_stable(directory: &Directory, leaf: &str) -> Result<StartupJournal> {
    for _ in 1..SNAPSHOT_ATTEMPTS {
        match load_in(directory, leaf) {
            // A writer may publish during the receipt scan. Start a fresh
            // observation inside the same pinned directory.
            Err(Failure::Store(StoreError::Refused(StoreFault::Changed))) => {}
            result => return result,
        }
    }
    load_in(directory, leaf)
}

fn empty() -> StartupJournal {
    StartupJournal {
        wire: "[]".to_owned(),
        changes: Vec::new(),
    }
}

fn load_in(directory: &Directory, leaf: &str) -> Result<StartupJournal> {
    let lock = format!("{leaf}.lock");
    let snapshot = document(leaf, &lock).load(directory).map_err(read_error)?;
    let Some(observed_stamp) = snapshot.stamp().cloned() else {
        return Ok(empty());
    };
    let wire = String::from_utf8(snapshot.bytes).map_err(|_| INVALID)?;
    let reader = JournalReceiptReader::new(directory, leaf);
    let changes = observe_rows(&wire, &reader)?;
    need(
        directory.stamp(leaf)?.as_ref() == Some(&observed_stamp),
        StoreFault::Changed,
    )?;
    Ok(StartupJournal { wire, changes })
}

fn observe_rows(wire: &str, reader: &JournalReceiptReader<'_>) -> Result<Vec<StartupChange>> {
    let mut seen = HashSet::new();
    let mut changes = Vec::new();
    let rows = parse_entries(wire).map_err(read_error)?;
    for (index, row) in rows.iter().enumerate() {
        let Value::Object(row) = row else {
            return Err(INVALID);
        };
        let id = text(row, "id")?;
        if !seen.insert(id) {
            return Err(Failure::Invalid("Duplicate move identifiers"));
        }
        let phase = String::from_utf16(text(row, "phase")?)
            .map_err(|_| INVALID)?
            .parse::<Phase>()
            .map_err(|_| INVALID)?;
        if let Some(change) = observe(reader, row, id, phase, index)? {
            changes.push(change);
        }
    }
    Ok(changes)
}

fn observe(
    reader: &JournalReceiptReader<'_>,
    row: &Object,
    id: &[u16],
    phase: Phase,
    index: usize,
) -> Result<Option<StartupChange>> {
    let resource = row.get("resourceIntent").is_some();
    let adopted =
        phase == Phase::Completed && !resource && is_text(row, "recoveryAction", "adopt-existing");
    let confirmed = if adopted {
        with_adoption_encodings(row, |candidates| reader.inspect(id, candidates))?
    } else {
        reader.inspect(id, &[])?
    };
    let effective = startup::persisted(phase, resource, adopted && !confirmed);
    if effective.phase == phase {
        return Ok(None);
    }
    Ok(Some(StartupChange {
        index: u32::try_from(index).map_err(|_| INVALID)?,
        phase: effective.phase,
        reason: effective.reason.filter(|_| row.get("error").is_none()),
    }))
}

pub(super) fn inspect_adoption(file: &Path, row: &Object, id: &[u16]) -> Result<bool> {
    with_adoption_encodings(row, |candidates| {
        plan_recovery_receipts::inspect_journal(file, id, candidates)
    })
}

fn with_adoption_encodings<T>(row: &Object, read: impl FnOnce(&[&str]) -> Result<T>) -> Result<T> {
    let wire = encode(row.clone());
    let ordered = adoption_order(row);
    let same_row = [
        Some(wire.as_str()),
        ordered.as_deref().filter(|ordered| *ordered != wire),
    ];
    let candidates: Vec<_> = same_row.into_iter().flatten().collect();
    read(&candidates)
}

fn adoption_order(row: &Object) -> Option<String> {
    let mut ordered = Object::default();
    for field in ADOPTION_ORDER {
        if let Some(value) = row.get(field) {
            ordered.set(field, value.clone());
        }
    }
    (ordered.len() == row.len()).then(|| encode(ordered))
}

fn encode(row: Object) -> String {
    let mut wire = String::new();
    js_json::stringify(&Value::Object(row), &mut wire);
    wire
}

fn text<'a>(row: &'a Object, field: &str) -> Result<&'a [u16]> {
    match row.get(field) {
        Some(Value::String(text)) if !text.is_empty() => Ok(text),
        _ => Err(INVALID),
    }
}

fn is_text(row: &Object, field: &str, value: &str) -> bool {
    text(row, field).is_ok_and(|text| text.iter().copied().eq(value.encode_utf16()))
}

fn read_error(error: StoreError) -> Failure {
    if error.code() == StoreFault::StoreBound.code() {
        return Failure::Invalid("Plan move journal exceeds its size bound");
    }
    error.into()
}
