//! Redact and bound the prompt labels exposed by session history.
use crate::office_sessions::transcripts::{
    observations::{blank, object, text},
    response_wire::{named, trim},
};
use regex::bytes::RegexSet;
use reverie_contracts::js_json::{Object, Value};
use std::sync::LazyLock;

const MAX_PREVIEW: usize = 120;
static HIDDEN: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSet::new([
    r"(?i-u)^(Caveat:|init\b|clear\b|resume\b|/[a-z][\w-]*\b|You are a |\[Request |Set model to )",
    r"(?i-u)^(Please )?(analyze|review) this codebase",
    r"(?i-u)^(Read|Implement the following) .+, then (search|list|check) ",
    r"(?i-u)^\d+ vulnerabilit",
    r"(?-u)\btoolu_",
    r"^[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]+",
    r"(?i-u)\b(sk-an[t]-|ANTHROPIC_API_KEY|API_KEY=|SECRET|TOKEN=)",
]).expect("static transcript redaction patterns")
});

pub(super) fn user(row: &Object) -> Option<Vec<u16>> {
    let message = object(row.get("message"))?;
    let content = match message.get("content") {
        Some(Value::String(units)) => units.as_slice(),
        Some(Value::Array(blocks)) => {
            let block = blocks
                .iter()
                .filter_map(|block| object(Some(block)))
                .find(|block| named(block, "type", "text"))?;
            text(block.get("text"))?
        }
        _ => return None,
    };
    let without_tags = strip_tags(content);
    let cleaned = strip(&without_tags, ansi_end);
    let mut result = flatten(trim(&cleaned));
    if result.len() < 8 || HIDDEN.is_match(String::from_utf16_lossy(&result).as_bytes()) {
        return None;
    }
    if result.len() > MAX_PREVIEW {
        result.truncate(MAX_PREVIEW);
        result.push(0x2026);
    }
    Some(result)
}

fn strip(input: &[u16], end: impl Fn(&[u16]) -> Option<usize>) -> Vec<u16> {
    let mut output = Vec::new();
    let mut cursor = 0;
    while cursor < input.len() {
        if let Some(length) = end(&input[cursor..]) {
            cursor += length;
        } else {
            output.push(input[cursor]);
            cursor += 1;
        }
    }
    output
}

fn strip_tags(mut input: &[u16]) -> Vec<u16> {
    let mut output = Vec::new();
    while let Some(start) = input.iter().position(|&unit| unit == u16::from(b'<')) {
        output.extend_from_slice(&input[..start]);
        input = &input[start..];
        let Some(end) = input.iter().position(|&unit| unit == u16::from(b'>')) else {
            break;
        };
        if end == 1 {
            output.extend_from_slice(&input[..=end]);
        }
        input = &input[end + 1..];
    }
    output.extend_from_slice(input);
    output
}

fn ansi_end(input: &[u16]) -> Option<usize> {
    let rest = input.strip_prefix(&[27, u16::from(b'[')])?;
    let end = rest.iter().position(|unit| !matches!(unit, 48..=57 | 59))?;
    u8::try_from(rest[end])
        .ok()
        .filter(u8::is_ascii_alphabetic)
        .map(|_| end + 3)
}

fn flatten(input: &[u16]) -> Vec<u16> {
    let mut output = Vec::new();
    let mut space = false;
    for &unit in input {
        if blank(unit) {
            space = true;
        } else {
            if std::mem::take(&mut space) {
                output.push(u16::from(b' '));
            }
            output.push(unit);
        }
    }
    output
}
