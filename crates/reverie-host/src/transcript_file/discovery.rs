//! Subagent discovery reads of a transcript or metadata sidecar.
use super::TranscriptFile;
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::chat_message::whitespace;
use std::{
    fs::{self, Metadata},
    io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const PROMPT_BYTES: u64 = 8 * 1024;
const PROMPT_LINES: usize = 5;

pub enum DiscoveryView {
    Facts,
    Opening,
    Sidecar,
}

pub struct FileObservation {
    pub size: u64,
    pub modified_at: f64,
    pub born_at: f64,
    pub text: Option<Vec<u16>>,
}

pub fn inspect(path: &Path, view: &DiscoveryView) -> io::Result<FileObservation> {
    if matches!(view, DiscoveryView::Facts) {
        return facts(&fs::metadata(path)?, None);
    }
    let mut file = TranscriptFile::open(path)?;
    let metadata = file.file.metadata()?;
    let text = match view {
        DiscoveryView::Opening => opening(&file.read_at(0, file.length.min(PROMPT_BYTES))?),
        DiscoveryView::Sidecar => sidecar(&file.read_at(0, file.length)?)?,
        DiscoveryView::Facts => None,
    };
    facts(&metadata, text)
}

fn facts(metadata: &Metadata, text: Option<Vec<u16>>) -> io::Result<FileObservation> {
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular subagent file",
        ));
    }
    let modified_at = milliseconds(metadata.modified()?);
    Ok(FileObservation {
        size: metadata.len(),
        modified_at,
        born_at: metadata
            .created()
            .map_or_else(|_| birth_fallback(metadata, modified_at), milliseconds),
        text,
    })
}

#[cfg(unix)]
fn birth_fallback(metadata: &Metadata, _modified_at: f64) -> f64 {
    use std::os::unix::fs::MetadataExt;
    metadata.ctime() as f64 * 1000.0 + metadata.ctime_nsec() as f64 / 1_000_000.0
}

#[cfg(not(unix))]
fn birth_fallback(_metadata: &Metadata, modified_at: f64) -> f64 {
    modified_at
}

fn milliseconds(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH).map_or_else(
        |before| -before.duration().as_secs_f64() * 1000.0,
        |after| after.as_secs_f64() * 1000.0,
    )
}

fn opening(bytes: &[u8]) -> Option<Vec<u16>> {
    let text = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    text.split(['\r', '\n'])
        .take(PROMPT_LINES)
        .find_map(user_text)
}

fn user_text(line: &str) -> Option<Vec<u16>> {
    let Value::Object(entry) = js_json::parse(line, 512).ok()? else {
        return None;
    };
    let Some(Value::Object(message)) = entry.get("message") else {
        return None;
    };
    if !is_kind(&entry, "user") {
        return None;
    }
    let text = match message.get("content")? {
        Value::String(text) => text,
        Value::Array(blocks) => block_text(blocks.first()?)?,
        _ => return None,
    };
    let start = text.iter().position(|unit| !whitespace(*unit))?;
    let end = text.iter().rposition(|unit| !whitespace(*unit))?;
    Some(text[start..=end].to_vec())
}

fn is_kind(object: &Object, expected: &str) -> bool {
    matches!(object.get("type"), Some(Value::String(kind)) if kind.iter().copied().eq(expected.encode_utf16()))
}

fn block_text(value: &Value) -> Option<&[u16]> {
    if let Value::Object(block) = value
        && is_kind(block, "text")
        && let Some(Value::String(text)) = block.get("text")
    {
        return Some(text);
    }
    None
}

fn sidecar(bytes: &[u8]) -> io::Result<Option<Vec<u16>>> {
    let Value::Object(mut object) =
        js_json::parse(&String::from_utf8_lossy(bytes), 512).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "Invalid subagent metadata JSON")
        })?
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a subagent metadata object",
        ));
    };
    Ok(["description", "agentType"]
        .into_iter()
        .find_map(|key| match object.remove_named(key) {
            Some(Value::String(text)) if !text.is_empty() => Some(text),
            _ => None,
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_native_peek_matches_line_limits_and_keeps_utf16() {
        let entry = br#"{"type":"user","message":{"content":[{"type":"text","text":"\u00a0\ud800Brief\ufeff "}]}}"#;
        let mut bytes = b"\r\ninvalid\n\r\nnot-json\r".to_vec();
        bytes.extend(entry);
        let mut expected = vec![0xd800];
        expected.extend("Brief".encode_utf16());
        assert_eq!(opening(&bytes), Some(expected));

        let mut too_late = b"\n\n\n\n\n".to_vec();
        too_late.extend(entry);
        assert_eq!(opening(&too_late), None);
    }

    #[test]
    fn sidecar_keeps_exact_description_and_refuses_a_partial_write() {
        assert_eq!(
            sidecar(br#"{"description":"\ud800","agentType":"general"}"#).unwrap(),
            Some(vec![0xd800])
        );
        assert_eq!(
            sidecar(br#"{"description":"","agentType":"general"}"#).unwrap(),
            Some("general".encode_utf16().collect())
        );
        assert!(sidecar(br#"{"description":"unfinished"#).is_err());
    }
}
