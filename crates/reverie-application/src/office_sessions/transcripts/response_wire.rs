//! Shared response-viewer projection for one admitted transcript.
use super::observations::{blank, equals, object, text};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_host::transcript_file::TranscriptFile;
use std::{io, path::Path};

pub(super) fn read(path: &Path, consume: impl FnMut(&str)) -> io::Result<()> {
    read_open(TranscriptFile::open(path)?, consume)
}

pub(super) fn read_open(mut file: TranscriptFile, mut consume: impl FnMut(&str)) -> io::Result<()> {
    let mut position = 0;
    loop {
        let records = file.records_at(position)?;
        for line in records.lines {
            consume(&line);
        }
        if !records.more {
            return Ok(());
        }
        position = records.position;
    }
}

pub(super) fn trim(body: &[u16]) -> &[u16] {
    let Some(first) = body.iter().position(|unit| !blank(*unit)) else {
        return &[];
    };
    let end = body.iter().rposition(|unit| !blank(*unit)).unwrap_or(first) + 1;
    &body[first..end]
}

pub(super) fn block_text(content: Option<&Value>, kinds: &[&str], separator: &[u16]) -> Vec<u16> {
    match content {
        Some(Value::String(body)) => body.clone(),
        Some(Value::Array(blocks)) => {
            let pieces: Vec<_> = blocks
                .iter()
                .filter_map(|block| object(Some(block)))
                .filter(|block| kinds.iter().any(|kind| named(block, "type", kind)))
                .filter_map(|block| text(block.get("text")))
                .collect();
            pieces.join(separator)
        }
        _ => Vec::new(),
    }
}

pub(super) fn named(row: &Object, key: &str, expected: &str) -> bool {
    text(row.get(key)).is_some_and(|value| equals(value, expected))
}

pub(super) fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

pub(super) fn timestamp(value: Option<&Value>) -> Value {
    value
        .filter(|value| js_json::truthy(value))
        .cloned()
        .unwrap_or_else(|| string(""))
}

pub(super) fn wire(body: Vec<u16>, timestamp: Value, messages: Option<Vec<Value>>) -> Value {
    let mut result = Object::default();
    result.set("text", Value::String(body));
    result.set("timestamp", timestamp);
    if let Some(messages) = messages {
        result.set("messages", Value::Array(messages));
    }
    Value::Object(result)
}
