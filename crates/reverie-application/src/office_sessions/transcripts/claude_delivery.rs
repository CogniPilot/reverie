//! Proof that Claude recorded a delivered line after it was sent to the pane.
use super::observations::{equals, object, text};
use reverie_contracts::js_json::{self, Value};
use reverie_host::transcript_file::{Identity, TranscriptFile};
use std::{collections::HashSet, path::PathBuf};

const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;
const JSON_DEPTH: usize = 128;

#[derive(Clone)]
pub struct Mark {
    path: PathBuf,
    identity: Identity,
    offset: u64,
}

impl Mark {
    pub fn capture(path: PathBuf) -> Option<Self> {
        let file = TranscriptFile::open_no_follow(&path).ok()?;
        Some(Self {
            path,
            identity: file.identity,
            offset: file.length,
        })
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// An incomplete, replaced or shrunk transcript does not confirm input.
    pub fn delivered(&self, line: &[u16], consumed: &HashSet<u64>) -> Option<u64> {
        if line.is_empty() {
            return None;
        }
        let mut file = TranscriptFile::open_no_follow(&self.path).ok()?;
        let appended = file.length.checked_sub(self.offset)?;
        if file.identity != self.identity || appended == 0 {
            return None;
        }
        let bytes = file
            .read_at(self.offset, appended.min(MAX_READ_BYTES))
            .ok()?;
        let mut position = self.offset;
        for row in bytes.split_inclusive(|&byte| byte == b'\n') {
            let Some(row) = row.strip_suffix(b"\n") else {
                break;
            };
            if !consumed.contains(&position) && contains_user_line(row, line) {
                return Some(position);
            }
            position += row.len() as u64 + 1;
        }
        None
    }
}

fn contains_user_line(row: &[u8], line: &[u16]) -> bool {
    let Ok(Value::Object(entry)) = js_json::parse(&String::from_utf8_lossy(row), JSON_DEPTH) else {
        return false;
    };
    if !text(entry.get("type")).is_some_and(|kind| equals(kind, "user"))
        || entry.get("isSidechain") == Some(&Value::Bool(true))
    {
        return false;
    }
    let Some(message) = object(entry.get("message")) else {
        return false;
    };
    if !text(message.get("role")).is_some_and(|role| equals(role, "user")) {
        return false;
    }
    match message.get("content") {
        Some(Value::String(units)) => contains(units, line),
        Some(Value::Array(blocks)) => blocks.iter().any(|block| {
            object(Some(block)).is_some_and(|block| {
                text(block.get("type")).is_some_and(|kind| equals(kind, "text"))
                    && text(block.get("text")).is_some_and(|units| contains(units, line))
            })
        }),
        _ => false,
    }
}

fn contains(units: &[u16], line: &[u16]) -> bool {
    if let (Ok(text), Ok(needle)) = (String::from_utf16(units), String::from_utf16(line)) {
        return text.contains(&needle);
    }
    units.windows(line.len()).any(|window| window == line)
}
