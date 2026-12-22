//! Redact diagnostic text before embedding it in prompts or reports.
use crate::chat_message::{WHITESPACE_PATTERN, trim};
use regex_lite::Regex;
use std::sync::LazyLock;

const SURROGATE_START: u32 = 0xd800;
const SURROGATE_END: u32 = 0xdfff;
const PRIVATE_START: u32 = 0xf0000;

static SECRETS: LazyLock<[(Regex, &'static str); 6]> = LazyLock::new(|| {
    let space = WHITESPACE_PATTERN;
    [
        (
            regex(r"\b(?:sk|pk|rk|ghp|gho|ghs|ghu|github_pat|xox[abprs])[-_][A-Za-z0-9_-]{6,}"),
            "[redacted]",
        ),
        (
            regex(&format!(r"(?i)\bBearer[{space}]+[^{space}]+")),
            "Bearer [redacted]",
        ),
        (
            regex(&format!(
                r"(?i)\b(password|passwd|secret|token|cookie|api[_-]?key|authorization)([{space}]*[:=][{space}]*)[^{space}]+"
            )),
            "${1}${2}[redacted]",
        ),
        (regex(r"\b[A-Fa-f0-9]{32,}\b"), "[redacted]"),
        (regex(r"[A-Za-z0-9+/_-]{40,}={0,2}"), "[redacted]"),
        (
            regex(&format!(r#"(?:/home|/root|~)/[^{space}'"]*"#)),
            "[path]",
        ),
    ]
});

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static diagnostic redaction pattern")
}

/// Flatten and redact with the installed Office's UTF-16 length semantics.
pub fn redact(text: &[u16], max_units: usize) -> Vec<u16> {
    // Every source code unit has a unique regex input character. Reserve a
    // supplementary range for surrogate units, including any unpaired ones.
    let mut text: String = text.iter().copied().map(encoded_unit).collect();
    for (pattern, replacement) in SECRETS.iter() {
        if let std::borrow::Cow::Owned(replaced) = pattern.replace_all(&text, *replacement) {
            text = replaced;
        }
    }
    let mut flat = Vec::new();
    let mut control_run = false;
    for unit in text.chars().map(decoded_unit) {
        let control = matches!(unit, 0..=0x1f | 0x7f);
        if !control || !control_run {
            flat.push(if control { u16::from(b' ') } else { unit });
        }
        control_run = control;
    }
    let mut result = trim(&flat).to_vec();
    if result.len() > max_units {
        result.truncate(max_units.saturating_sub(1));
        if max_units > 0 {
            result.push(0x2026);
        }
    }
    result
}

fn encoded_unit(unit: u16) -> char {
    let code = u32::from(unit);
    let code = if (SURROGATE_START..=SURROGATE_END).contains(&code) {
        code - SURROGATE_START + PRIVATE_START
    } else {
        code
    };
    char::from_u32(code).expect("mapped UTF-16 unit is a scalar")
}

fn decoded_unit(character: char) -> u16 {
    let code = u32::from(character);
    let unit = if code >= PRIVATE_START {
        code - PRIVATE_START + SURROGATE_START
    } else {
        code
    };
    u16::try_from(unit).expect("diagnostic output uses mapped UTF-16 units")
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn redacts_before_clipping_and_preserves_utf16_units() {
        let text: Vec<u16> =
            " \u{feff}bearer\u{a0}abc home=/home/fake/config\r\nPASSWORD\t=\tplaceholder “😀” "
                .encode_utf16()
                .collect();
        assert_eq!(
            String::from_utf16(&redact(&text, 100)).unwrap(),
            "Bearer [redacted] home=[path] PASSWORD = [redacted] “😀”"
        );
        let text = [0xd83d, 0xde00, 0xdc00, u16::from(b'x')];
        assert_eq!(redact(&text, 4), text);
        assert_eq!(redact(&text, 2), [0xd83d, 0x2026]);
    }
}
