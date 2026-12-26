use super::{InvalidObservation, Value, integer, object};
use regex_lite::{Captures, Regex};
use std::sync::LazyLock;

pub const EXIT_LINES: usize = 12;
pub const EXIT_LINE_UNITS: usize = 240;
const PREFIX: &str = "EXITED ";
const BOUND: usize = 16 * 1024;
const SPACE: &str =
    r"\x09-\x0D \u{00A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}";

pub struct Exit {
    pub status: Option<i32>,
    pub signal: Option<i32>,
    pub lines: Vec<String>,
}

impl Exit {
    pub fn decode(text: &str) -> Result<Option<Self>, InvalidObservation> {
        let Some(body) = text.strip_prefix(PREFIX) else {
            return Ok(None);
        };
        if text.len() > BOUND || !body.ends_with('\n') {
            return Err(InvalidObservation);
        }
        decoded(body).map(Some).ok_or(InvalidObservation)
    }
}

fn decoded(body: &str) -> Option<Exit> {
    let data = object(body, BOUND, 2)?;
    if data.len() != 3 {
        return None;
    }
    let status = nullable_integer(data.get("status")?, 0, 255)?;
    let signal = nullable_integer(data.get("signal")?, 1, 128)?;
    if status.is_none() && signal.is_none() {
        return None;
    }
    let Value::Array(lines) = data.get("lines")? else {
        return None;
    };
    if lines.len() > 64 {
        return None;
    }
    let lines = lines.iter().map(line_units).collect::<Option<Vec<_>>>()?;
    Some(Exit {
        status,
        signal,
        lines: clean_lines(lines),
    })
}

fn nullable_integer(value: &Value, min: i32, max: i32) -> Option<Option<i32>> {
    if *value == Value::Null {
        return Some(None);
    }
    integer(value, min, max).map(|value| Some(value as i32))
}

fn line_units(line: &Value) -> Option<Vec<u16>> {
    match line {
        Value::String(units) if units.len() <= 4096 => Some(units.clone()),
        _ => None,
    }
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b(?:\[[0-9;?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)?|[@-Z\\-_])")
        .expect("fixed provider terminal escapes")
});
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i)\b([A-Za-z0-9_.-]*(?:api[_-]?key|token|secret|password|passwd|authorization|credential)[A-Za-z0-9_.-]*)([{SPACE}]*[=:][{SPACE}]*)((?:Bearer|Basic)[{SPACE}]+[^{SPACE}]+|"[^"]*"|'[^']*'|[^{SPACE}]+)"#,
    ))
    .expect("fixed provider credential assignment")
});
static BEARER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(Bearer|Basic)[{SPACE}]+[A-Za-z0-9._~+/=-]{{8,}}"
    ))
    .expect("fixed provider authorization")
});
static URL_USERINFO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"\b([a-zA-Z][a-zA-Z0-9+.-]*://)[^{SPACE}/@]+@"))
        .expect("fixed provider URL user information")
});
static PROVIDER_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:sk|pk|rk|ghp|gho|ghs|github_pat|xai|hf)[-_][A-Za-z0-9_-]{12,}")
        .expect("fixed provider key")
});
static OPAQUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Za-z0-9_-]{40,}\b").expect("fixed long provider credential")
});

pub fn redact_output(line: &str) -> String {
    let text = ASSIGNMENT.replace_all(line, "${1}${2}[redacted]");
    let text = BEARER.replace_all(&text, "${1} [redacted]");
    let text = URL_USERINFO.replace_all(&text, "${1}[redacted]@");
    let text = PROVIDER_KEY.replace_all(&text, "[redacted]");
    OPAQUE.replace_all(&text, opaque).into_owned()
}

fn opaque(capture: &Captures<'_>) -> String {
    let token = &capture[0];
    if token.bytes().any(|byte| byte.is_ascii_digit())
        && token.bytes().any(|byte| byte.is_ascii_alphabetic())
    {
        "[redacted]".to_owned()
    } else {
        token.to_owned()
    }
}

pub fn exit_lines(lines: Vec<String>) -> Vec<String> {
    clean_lines(lines.into_iter().map(|line| line.encode_utf16().collect()))
}

fn clean_lines(lines: impl IntoIterator<Item = Vec<u16>>) -> Vec<String> {
    let mut lines: Vec<_> = lines.into_iter().filter_map(printable).collect();
    lines.drain(..lines.len().saturating_sub(EXIT_LINES));
    lines
        .into_iter()
        .map(|line| bounded(&redact_output(&line)))
        .collect()
}

fn printable(units: Vec<u16>) -> Option<String> {
    let text = String::from_utf16_lossy(&units[..units.len().min(2000)]);
    let sanitized: String = ANSI
        .replace_all(&text, "")
        .chars()
        .map(|character| match character {
            '\x00'..='\x1f' | '\u{007f}'..='\u{009f}' | '\u{2028}' | '\u{2029}' => ' ',
            _ => character,
        })
        .collect();
    let line = sanitized.trim_end_matches(ecma_space);
    (!line.is_empty()).then(|| line.to_owned())
}

fn ecma_space(character: char) -> bool {
    matches!(character, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}'
        | '\u{3000}' | '\u{feff}')
}

fn bounded(line: &str) -> String {
    let units: Vec<_> = line.encode_utf16().collect();
    if units.len() <= EXIT_LINE_UNITS {
        return line.to_owned();
    }
    let mut text = String::from_utf16_lossy(&units[..EXIT_LINE_UNITS - 1]);
    text.push('…');
    text
}
