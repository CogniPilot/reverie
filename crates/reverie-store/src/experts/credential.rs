//! Text that looks like a secret, as the console's patterns find it. The matched text is never kept.
use super::check::enumerated;
use reverie_contracts::js_json::Value;
use reverie_core::chat_message::whitespace;

/// The dotted path of the first string inside `value` that looks like a credential.
pub(super) fn find(value: &Value, path: &str) -> Option<String> {
    match value {
        Value::String(text) => looks_like_credential(text).then(|| {
            if path.is_empty() {
                "value".to_owned()
            } else {
                path.to_owned()
            }
        }),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(index, item)| find(item, &format!("{path}[{index}]"))),
        Value::Object(object) => enumerated(object).into_iter().find_map(|key| {
            let name = String::from_utf16_lossy(key);
            let inner = if path.is_empty() {
                name
            } else {
                format!("{path}.{name}")
            };
            find(object.get_units(key)?, &inner)
        }),
        _ => None,
    }
}

pub(super) fn looks_like_credential(text: &[u16]) -> bool {
    (0..text.len()).any(|start| {
        let rest = &text[start..];
        let boundary = start == 0 || !word(text[start - 1]);
        boundary && prefixed(rest)
            || private_key(rest)
            || run(rest, token) >= 40 && (start == 0 || !token(text[start - 1]))
            || url_password(rest)
    })
}

/// The patterns that begin at a word boundary.
fn prefixed(rest: &[u16]) -> bool {
    after(rest, "sk-").is_some_and(|tail| run(tail, token) >= 16)
        || after(rest, "ghp_").is_some_and(|tail| run(tail, alphanumeric) >= 20)
        || after(rest, "github_pat_").is_some_and(|tail| run(tail, word) >= 20)
        || slack(rest)
        || access_key(rest)
}

/// `xox[abprs]-[A-Za-z0-9-]{10,}`.
fn slack(rest: &[u16]) -> bool {
    let Some(tail) = after(rest, "xox") else {
        return false;
    };
    let kind = tail.first().and_then(|unit| u8::try_from(*unit).ok());
    matches!(kind, Some(b'a' | b'b' | b'p' | b'r' | b's'))
        && after(&tail[1..], "-")
            .is_some_and(|key| run(key, |unit| alphanumeric(unit) || unit == 0x2d) >= 10)
}

/// `AKIA[0-9A-Z]{16}\b`.
fn access_key(rest: &[u16]) -> bool {
    let upper = |unit: u16| matches!(unit, 0x30..=0x39 | 0x41..=0x5a);
    after(rest, "AKIA").is_some_and(|tail| {
        tail.len() >= 16
            && tail[..16].iter().copied().all(upper)
            && tail.get(16).is_none_or(|next| !word(*next))
    })
}

/// `BEGIN [A-Z ]*PRIVATE KEY`.
fn private_key(rest: &[u16]) -> bool {
    let Some(tail) = after(rest, "BEGIN ") else {
        return false;
    };
    let label = run(tail, |unit| matches!(unit, 0x20 | 0x41..=0x5a));
    (0..=label).any(|skip| after(&tail[skip..], "PRIVATE KEY").is_some())
}

/// `://[^\s/@:]+:[^\s/@]+@`: a URL with a user and a password.
fn url_password(rest: &[u16]) -> bool {
    let Some(tail) = after(rest, "://") else {
        return false;
    };
    let length = run(tail, |unit| {
        !whitespace(unit) && unit != u16::from(b'/') && unit != u16::from(b'@')
    });
    let colon = tail[..length]
        .iter()
        .position(|unit| *unit == u16::from(b':'));
    tail.get(length) == Some(&u16::from(b'@'))
        && colon.is_some_and(|colon| colon >= 1 && colon + 1 < length)
}

fn after<'a>(text: &'a [u16], prefix: &str) -> Option<&'a [u16]> {
    let mut rest = text;
    for unit in prefix.encode_utf16() {
        rest = rest.strip_prefix(&[unit])?;
    }
    Some(rest)
}

fn run(text: &[u16], class: impl Fn(u16) -> bool) -> usize {
    text.iter().take_while(|unit| class(**unit)).count()
}

fn alphanumeric(unit: u16) -> bool {
    matches!(unit, 0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a)
}

/// `\w` without the Unicode flag.
fn word(unit: u16) -> bool {
    alphanumeric(unit) || unit == u16::from(b'_')
}

/// `[A-Za-z0-9_-]`.
fn token(unit: u16) -> bool {
    word(unit) || unit == u16::from(b'-')
}
