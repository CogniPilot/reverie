//! Persistence for the installed session lifecycle JSONL history.
use crate::{
    audit_line,
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Edit},
    private_fs::{Directory, Stamp, owned_stamp},
};
use reverie_contracts::js_json::{self, Object, Value};
use std::{fs::File, path::Path, time::Duration};

const RETENTION_THRESHOLD: usize = 10_000;
const RETAINED_ENTRIES: usize = 8_000;
const WAIT: Duration = Duration::from_secs(2);
const JSON_DEPTH: usize = 128;

#[derive(Default)]
pub struct Query {
    pub session_id: Option<String>,
    pub event: Option<String>,
    pub since: Option<f64>,
    pub limit: Option<f64>,
}

impl Query {
    fn matches(&self, record: &Object) -> bool {
        matches_text(record, "sessionId", self.session_id.as_deref())
            && matches_text(record, "event", self.event.as_deref())
            && !matches!(
                (self.since, record.get("ts")),
                (Some(since), Some(Value::Number(time))) if *time < since
            )
    }
}

fn matches_text(record: &Object, field: &str, filter: Option<&str>) -> bool {
    filter.filter(|value| !value.is_empty()).is_none_or(|value| {
        matches!(record.get(field), Some(Value::String(units)) if units.iter().copied().eq(value.encode_utf16()))
    })
}

fn stamp(file: &File) -> Result<Stamp> {
    let identity = owned_stamp(file)?;
    need(identity.allows_owner_append(), StoreFault::PrivateFile)?;
    Ok(identity)
}

fn with_document<T>(
    file: &Path,
    apply: impl FnOnce(Document<'_>, Directory) -> Result<T>,
) -> Result<T> {
    let (Some(root), Some(name)) = (
        file.parent(),
        file.file_name().and_then(|name| name.to_str()),
    ) else {
        return Err(StoreError::Refused(StoreFault::InvalidPath));
    };
    let lock = format!(".{name}.lock");
    let document = Document {
        name,
        lock: &lock,
        temporary: ".lifecycle-",
        bound: isize::MAX as usize,
        stamp,
    };
    apply(document, Directory::open_owner_writable(root)?)
}

/// Append a serialized event from an admitted session or Office publisher.
pub fn append(file: &Path, record: &str) -> Result<()> {
    need(
        !record.contains(['\r', '\n'])
            && matches!(js_json::parse(record, JSON_DEPTH), Ok(Value::Object(_))),
        StoreFault::InvalidPath,
    )?;
    let mut line = record.as_bytes().to_vec();
    line.push(b'\n');
    with_document(file, |document, directory| {
        document.transact(directory, WAIT, |directory, lock, attempted| {
            directory.check()?;
            directory.check_lock_named(lock, document.lock)?;
            *attempted = true;
            audit_line::append(directory, document.name, &line)
        })
    })
}

/// Return existing event records newest first, preserving the installed JSON fields.
pub fn query(file: &Path, filter: &Query) -> Result<String> {
    with_document(file, |document, directory| {
        document.transact(directory, WAIT, |directory, _, _| {
            let history = document.load(directory)?;
            let text = String::from_utf8_lossy(&history.bytes);
            Ok(select(&text, filter))
        })
    })
}

fn select(text: &str, filter: &Query) -> String {
    let limit = filter.limit.unwrap_or(200.0).ceil() as usize;
    let records = lines(text)
        .rev()
        .filter(|line| {
            matches!(js_json::parse(line, JSON_DEPTH), Ok(Value::Object(row)) if filter.matches(&row))
        })
        .take(limit)
        .collect::<Vec<_>>();
    format!("[{}]", records.join(","))
}

/// Preserve the newest existing lines through a checked atomic replacement.
pub fn trim(file: &Path) -> Result<()> {
    with_document(file, |document, directory| {
        document.update_from(directory, WAIT, |history| {
            let text = String::from_utf8_lossy(&history.bytes);
            let records = lines(&text).collect::<Vec<_>>();
            if records.len() <= RETENTION_THRESHOLD {
                return Ok(Edit::Keep(()));
            }
            let mut retained = records[records.len() - RETAINED_ENTRIES..].join("\n");
            retained.push('\n');
            Ok(Edit::Replace(retained.into_bytes(), ()))
        })
    })
}

fn lines(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.trim_matches(|value: char| value.is_whitespace() || value == '\u{feff}')
        .split('\n')
        .filter(|line| !line.is_empty())
}
