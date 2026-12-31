//! Classification over the original UTF-16 lines. Prompt indentation takes
//! precedence over all structural markers, including nested prompt glyphs.
use super::{blank, trim};

pub(super) const PROMPT: u16 = 0x203a;

fn starts(line: &[u16], prefix: &[u8]) -> bool {
    line.len() >= prefix.len()
        && line
            .iter()
            .zip(prefix)
            .all(|(&v, p)| u8::try_from(v).is_ok_and(|b| b.eq_ignore_ascii_case(p)))
}

fn field(line: &[u16]) -> bool {
    [b"model:".as_slice(), b"directory:"]
        .iter()
        .any(|key| starts(line, key) && line.get(key.len()).copied().is_some_and(blank))
}

pub(super) fn startup(line: &[u16]) -> bool {
    let text = trim(line);
    if text.is_empty() || matches!(text[0], 0x256d | 0x2570 | 0x2502 | 0x2500) || field(text) {
        return true;
    }
    text.strip_prefix(&[62, 95])
        .is_some_and(|rest| starts(trim(rest), b"OpenAI Codex"))
}

fn dash(v: u16) -> bool {
    matches!(v, 45 | 0x2500)
}

pub(super) fn separator(text: &[u16]) -> bool {
    text.len() >= 8 && text.iter().all(|&v| dash(v) || blank(v))
}

/// Mirror the greedy leading and lazy middle captures without backtracking
/// over long dash runs. An all-dash line leaves one unit in the middle.
pub(super) fn divider(text: &[u16]) -> Option<&[u16]> {
    let n = text.len();
    if n < 5 || !dash(text[0]) {
        return None;
    }
    let trail = text.iter().rev().take_while(|&&v| dash(v)).count();
    if trail < 3 {
        return None;
    }
    let mut start = text.iter().take_while(|&&v| dash(v)).count().min(n - 4);
    while start < n - 4 && blank(text[start]) {
        start += 1;
    }
    let mut end = n - trail;
    while end > 0 && blank(text[end - 1]) {
        end -= 1;
    }
    let middle = trim(&text[start..end.max(start + 1)]);
    (!middle.is_empty()).then_some(middle)
}

fn word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|v| v.is_ascii_alphanumeric() || v == b'_')
}

fn first_word(line: &[u16]) -> &[u16] {
    &line[..line.iter().take_while(|&&v| word(v)).count()]
}

fn bullet(text: &[u16]) -> Option<&[u16]> {
    (text.len() > 2 && matches!(text[0], 0x2022 | 42 | 45) && blank(text[1]))
        .then(|| trim(&text[1..]))
}

pub(super) fn box_drawing(text: &[u16]) -> bool {
    matches!(text.first().copied(), Some(0x2502 | 0x251c | 0x2514))
}

pub(super) fn tool(text: &[u16], next_box: impl FnOnce() -> bool) -> bool {
    let Some(rest) = bullet(text) else {
        return false;
    };
    let verb = first_word(rest);
    if verb.len() > 10 {
        return false;
    }
    match String::from_utf16_lossy(verb).as_str() {
        "Calling" | "Called" => true,
        "Explored" | "Viewed" | "Read" | "Edited" | "Updated" | "Created" | "Deleted" | "Ran"
        | "Searched" | "Opened" | "Listed" | "Found" | "Applied" | "Patched" | "Used" | "Wrote"
        | "Executed" | "Modified" | "Analyzed" | "Compared" | "Fetched" | "Installed" => next_box(),
        _ => false,
    }
}

fn progress(text: &[u16]) -> bool {
    let Some(body) = bullet(text) else {
        return false;
    };
    let verb = first_word(body);
    starts(body, b"working")
        || starts(body, b"thinking")
        || starts(body, b"loading")
        || exact(verb, b"starting")
        || exact(verb, b"waiting")
}

fn exact(word: &[u16], key: &[u8]) -> bool {
    word.len() == key.len() && starts(word, key)
}

fn model(line: &[u16]) -> bool {
    let name = first_word(line);
    exact(name, b"gpt")
        || exact(name, b"claude")
        || exact(name, b"gemini")
        || name.len() == 2 && starts(name, b"o") && matches!(name[1], 48..=57)
}

pub(super) fn status(text: &[u16]) -> bool {
    if field(text) || starts(text, b"tip:") || progress(text) {
        return true;
    }
    let dot = text.contains(&0xb7);
    if dot && model(text) {
        return true;
    }
    let mut context = false;
    for part in text.split(|&v| !word(v)) {
        if exact(part, b"context") {
            context = true;
        } else if (context && exact(part, b"left")) || (dot && exact(part, b"ready")) {
            return true;
        }
    }
    if !text.contains(&47) {
        return false;
    }
    const HINT: &[u8] = b"/model to change";
    text.windows(HINT.len() + 1).enumerate().any(|(i, window)| {
        window[1] == 47
            && word(window[0])
            && starts(&window[1..], HINT)
            && text.get(i + window.len()).is_none_or(|&unit| !word(unit))
    })
}

pub(super) fn prompt_continuation(line: &[u16]) -> bool {
    let spaces = line.iter().take_while(|&&v| v == 32).count();
    spaces >= 2 && line.get(spaces).is_some_and(|&v| !blank(v))
}

pub(super) fn indented(line: &[u16], min: usize) -> bool {
    line.len() > min && line[..min].iter().all(|&v| blank(v))
}

pub(super) fn markdown(text: &[u16]) -> bool {
    let Some(&first) = text.first() else {
        return false;
    };
    match first {
        35 => {
            let count = text.iter().take_while(|&&v| v == 35).count();
            count <= 6 && text.get(count).copied().is_some_and(blank)
        }
        62 | 45 | 42 | 43 => text.get(1).copied().is_some_and(blank),
        96 | 126 => text.starts_with(&[first; 3]),
        124 => true,
        48..=57 => {
            let digits = text.iter().take_while(|&&v| matches!(v, 48..=57)).count();
            matches!(text.get(digits).copied(), Some(46 | 41))
                && text.get(digits + 1).copied().is_some_and(blank)
        }
        _ => false,
    }
}
