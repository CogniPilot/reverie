//! Exact decoding and transaction visibility for the existing chat journal.
use crate::{chat_archive, chat_database::Error};
use indexmap::IndexSet;
use reverie_contracts::js_json::{self, ParseError, Value};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::Path,
};

// Use the same bound as the installed settings JSON codec. Refuse an otherwise
// valid deeper record; silently dropping it as torn could lose a committed row.
pub(crate) const MAX_DEPTH: usize = reverie_contracts::settings_v1::MAX_DEPTH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Message,
    Room,
    Deleted,
    Void,
    Other,
}

pub(crate) struct Record {
    pub(crate) value: Value,
    pub(crate) at: f64,
    pub(crate) kind: Kind,
}

impl Record {
    fn decode(value: Value) -> Option<Self> {
        let at = number(field(&value, "archivedAt"))?;
        let name = field(&value, "kind");
        let kind = match units(name) {
            Some(kind) if kind.iter().copied().eq("void".encode_utf16()) => Kind::Void,
            Some(kind) if kind.iter().copied().eq("room".encode_utf16()) => Kind::Room,
            Some(kind) if kind.iter().copied().eq("room-deleted".encode_utf16()) => Kind::Deleted,
            Some(kind) if kind.iter().copied().eq("message".encode_utf16()) => Kind::Message,
            _ if name.is_none() => Kind::Message,
            _ => Kind::Other,
        };
        let received = Self { value, at, kind };
        match kind {
            Kind::Void => {
                received.txn()?;
            }
            Kind::Message => {
                received.room()?;
                units(field(received.message()?, "id"))?;
            }
            Kind::Room => {
                received.room()?;
                units(field(field(&received.value, "data")?, "id"))?;
            }
            Kind::Deleted | Kind::Other => {
                received.room()?;
            }
        }
        Some(received)
    }

    pub(crate) fn room(&self) -> Option<&[u16]> {
        units(field(&self.value, "roomId"))
    }
    pub(crate) fn txn(&self) -> Option<&[u16]> {
        units(field(&self.value, "txn"))
    }
    pub(crate) fn message(&self) -> Option<&Value> {
        field(&self.value, "message")
    }
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(object) => object.get(key),
        _ => None,
    }
}

pub(crate) fn units(value: Option<&Value>) -> Option<&[u16]> {
    match value {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

pub(crate) fn number(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => Some(*number),
        _ => None,
    }
}

fn blank(line: &str) -> bool {
    // ECMAScript trim treats the BOM as whitespace but does not treat NEL as whitespace.
    line.chars().all(|character| {
        character == '\u{feff}' || (character.is_whitespace() && character != '\u{0085}')
    })
}

fn scan(
    files: chat_archive::ArchiveReader,
    mut visit: impl FnMut(Record, &str) -> Result<(), Error>,
) -> Result<usize, Error> {
    let mut torn = 0;
    for file in files {
        for line in file?.split('\n').filter(|line| !blank(line)) {
            let Some(record) = decode_line(line)? else {
                torn += 1;
                continue;
            };
            visit(record, line)?;
        }
    }
    Ok(torn)
}

fn decode_line(line: &str) -> Result<Option<Record>, Error> {
    match js_json::parse(line, MAX_DEPTH) {
        Ok(value) => Ok(Record::decode(value)),
        Err(ParseError::Syntax) => Ok(None),
        Err(ParseError::Depth) => Err(Error::Limit(
            "Chat journal entry exceeds the JSON depth limit",
        )),
    }
}

pub(crate) fn time_order(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

pub(crate) struct Journal {
    pub(crate) entries: Vec<Record>,
    pub(crate) torn: usize,
}

impl Journal {
    pub(crate) fn read(dir: &Path) -> Result<Self, Error> {
        let mut entries = Vec::new();
        let torn = scan(chat_archive::read_files(dir, false)?, |record, _| {
            entries.push(record);
            Ok(())
        })?;
        entries.sort_by(|a, b| time_order(a.at, b.at));
        Ok(Self { entries, torn })
    }

    pub(crate) fn standing(&self) -> impl Iterator<Item = &Record> {
        let voided: HashSet<_> = self
            .entries
            .iter()
            .filter(|record| record.kind == Kind::Void)
            .filter_map(Record::txn)
            .collect();
        self.entries
            .iter()
            .filter(move |record| retained(record.kind, record.txn(), &voided))
    }

    pub(crate) fn receipts(&self) -> Vec<String> {
        self.standing()
            .filter_map(Record::txn)
            .filter(|id| !id.is_empty())
            .map(String::from_utf16_lossy)
            .collect::<IndexSet<_>>()
            .into_iter()
            .collect()
    }
}

fn retained(kind: Kind, txn: Option<&[u16]>, voided: &HashSet<&[u16]>) -> bool {
    kind != Kind::Void && txn.is_none_or(|id| id.is_empty() || !voided.contains(id))
}

struct AuditLine {
    at: f64,
    kind: Kind,
    txn: Option<Vec<u16>>,
    raw: String,
}

/// Return the original JSON values in chronological order. Keeping raw text here
/// retains all ECMAScript numbers and escaped UTF-16 in the inspection view.
pub fn audit_json(dir: &Path, plain_only: bool, standing_only: bool) -> Result<String, Error> {
    let mut lines = Vec::new();
    let torn = scan(chat_archive::read_files(dir, plain_only)?, |record, raw| {
        lines.push(AuditLine {
            at: record.at,
            kind: record.kind,
            txn: record.txn().map(<[u16]>::to_vec),
            raw: raw.to_owned(),
        });
        Ok(())
    })?;
    lines.sort_by(|a, b| time_order(a.at, b.at));
    let voided: HashSet<_> = lines
        .iter()
        .filter(|record| record.kind == Kind::Void)
        .filter_map(|record| record.txn.as_deref())
        .collect();
    let mut output = format!("{{\"torn\":{torn},\"lines\":[");
    let mut separator = "";
    for line in &lines {
        if !standing_only || retained(line.kind, line.txn.as_deref(), &voided) {
            output.push_str(separator);
            output.push_str(&line.raw);
            separator = ",";
        }
    }
    output.push_str("]}");
    Ok(output)
}

/// Keep the first chronological appearance of each candidate receipt while
/// collecting voids from the active plain journals. Packed weeks can predate
/// the database receipt history after an upgrade or an old archive rebuild.
pub(crate) fn unvoided_transactions(
    files: chat_archive::ArchiveReader,
) -> Result<Vec<String>, Error> {
    let mut voided = HashSet::new();
    let mut positions = HashMap::new();
    let mut ordinal = 0;
    scan(files, |record, _| {
        if record.txn().is_none() && truthy(field(&record.value, "txn")) {
            return Err(Error::Limit(
                "Chat journal has a non-string transaction identity",
            ));
        }
        ordinal += 1;
        let Some(id) = record.txn().filter(|id| !id.is_empty()) else {
            return Ok(());
        };
        if record.kind == Kind::Void {
            voided.insert(id.to_vec());
        } else {
            let candidate = (record.at, ordinal);
            positions
                .entry(id.to_vec())
                .and_modify(|first| *first = std::cmp::min_by(*first, candidate, by_occurrence))
                .or_insert(candidate);
        }
        Ok(())
    })?;
    let mut ordered: Vec<_> = positions
        .into_iter()
        .filter(|(id, _)| !voided.contains(id))
        .collect();
    ordered.sort_by(|(_, a), (_, b)| by_occurrence(a, b));
    Ok(ordered
        .into_iter()
        .map(|(id, _)| String::from_utf16_lossy(&id))
        .collect::<IndexSet<_>>()
        .into_iter()
        .collect())
}

fn by_occurrence(left: &(f64, usize), right: &(f64, usize)) -> Ordering {
    time_order(left.0, right.0).then_with(|| left.1.cmp(&right.1))
}

pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::Number(number)) => *number != 0.0 && !number.is_nan(),
        Some(Value::String(units)) => !units.is_empty(),
        _ => true,
    }
}
