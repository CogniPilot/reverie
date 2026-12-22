//! Rewrite a JavaScript pattern in the common subset into the equivalent `regex` source.
use super::Refusal;
use crate::screen_text::JS_SPACE_CLASS;

const DIGIT: &str = "0-9";
const WORD: &str = "0-9A-Za-z_";
/// JavaScript's `.` without the `s` flag: anything but a line terminator.
const DOT: &str = r"[^\n\r\u{2028}\u{2029}]";

struct Source {
    chars: Vec<(usize, char)>,
    end: usize,
}

impl Source {
    fn at(&self, index: usize) -> Option<char> {
        self.chars.get(index).map(|&(_, character)| character)
    }

    fn offset(&self, index: usize) -> usize {
        self.chars
            .get(index)
            .map_or(self.end, |&(offset, _)| offset)
    }

    fn refuse(&self, index: usize, construct: &str) -> Refusal {
        Refusal::Unsupported {
            construct: construct.to_owned(),
            at: self.offset(index),
        }
    }
}

pub(super) fn translate(source: &str) -> Result<String, Refusal> {
    let text = Source {
        chars: source.char_indices().collect(),
        end: source.len(),
    };
    let mut out = String::with_capacity(source.len() * 2);
    let mut index = 0;
    while let Some(character) = text.at(index) {
        index = match character {
            '\\' => escape(&text, index, &mut out, false)?,
            '[' => class(&text, index, &mut out)?,
            '(' => group(&text, index, &mut out)?,
            '{' => brace(&text, index, &mut out),
            '.' => push(&mut out, DOT, index),
            '}' | ']' => push(&mut out, &regex::escape(&character.to_string()), index),
            _ => {
                out.push(character);
                index + 1
            }
        };
    }
    Ok(out)
}

fn push(out: &mut String, text: &str, index: usize) -> usize {
    out.push_str(text);
    index + 1
}

/// `(?:` is the only group prefix both engines read alike.
fn group(text: &Source, index: usize, out: &mut String) -> Result<usize, Refusal> {
    if text.at(index + 1) != Some('?') {
        out.push('(');
        return Ok(index + 1);
    }
    let construct = match (text.at(index + 2), text.at(index + 3)) {
        (Some(':'), _) => {
            out.push_str("(?:");
            return Ok(index + 3);
        }
        (Some('='), _) => "a look-ahead (?=",
        (Some('!'), _) => "a negative look-ahead (?!",
        (Some('<'), Some('=' | '!')) => "a look-behind",
        (Some('<'), _) => "a named group (?<",
        _ => "an inline flag group",
    };
    Err(text.refuse(index, construct))
}

/// A counted repetition stays one; any other brace is a literal in JavaScript.
fn brace(text: &Source, index: usize, out: &mut String) -> usize {
    let mut cursor = index + 1;
    let digits = |cursor: &mut usize| {
        let start = *cursor;
        while text.at(*cursor).is_some_and(|c| c.is_ascii_digit()) {
            *cursor += 1;
        }
        *cursor > start
    };
    let mut counted = digits(&mut cursor);
    if counted && text.at(cursor) == Some(',') {
        cursor += 1;
        digits(&mut cursor);
    }
    counted &= text.at(cursor) == Some('}');
    if !counted {
        out.push_str(r"\{");
        return index + 1;
    }
    for position in index..=cursor {
        out.extend(text.at(position));
    }
    cursor + 1
}

fn class(text: &Source, index: usize, out: &mut String) -> Result<usize, Refusal> {
    let mut cursor = index + 1;
    out.push('[');
    if text.at(cursor) == Some('^') {
        out.push('^');
        cursor += 1;
    }
    if text.at(cursor) == Some(']') {
        return Err(text.refuse(index, "an empty class ([] or [^])"));
    }
    loop {
        let Some(character) = text.at(cursor) else {
            return Err(Refusal::Invalid("unterminated character class".to_owned()));
        };
        cursor = match character {
            ']' => return Ok(push(out, "]", cursor)),
            '\\' => escape(text, cursor, out, true)?,
            '-' => class_hyphen(text, cursor, out)?,
            '[' | '&' | '~' => push(out, &regex::escape(&character.to_string()), cursor),
            _ => push(out, &character.to_string(), cursor),
        };
    }
}

/// A hyphen next to a class escape is a literal in JavaScript; `--` is a set operation in Rust.
fn class_hyphen(text: &Source, index: usize, out: &mut String) -> Result<usize, Refusal> {
    if text.at(index + 1) == Some('-') {
        return Err(text.refuse(index, "a doubled hyphen (--) in a class"));
    }
    let before = index >= 2 && text.at(index - 2) == Some('\\') && set_escape(text.at(index - 1));
    let after = text.at(index + 1) == Some('\\') && set_escape(text.at(index + 2));
    Ok(push(out, if before || after { r"\-" } else { "-" }, index))
}

fn set_escape(character: Option<char>) -> bool {
    matches!(character, Some('d' | 'D' | 'w' | 'W' | 's' | 'S'))
}

/// The JavaScript meaning of a class escape, as a class of its own or as class members.
fn set(letter: char, in_class: bool) -> Option<String> {
    let (members, negated) = match letter {
        'd' => (DIGIT, false),
        'D' => (DIGIT, true),
        'w' => (WORD, false),
        'W' => (WORD, true),
        's' => (JS_SPACE_CLASS, false),
        'S' => (JS_SPACE_CLASS, true),
        _ => return None,
    };
    Some(match (in_class, negated) {
        (true, false) => members.to_owned(),
        (_, true) => format!("[^{members}]"),
        (false, false) => format!("[{members}]"),
    })
}

fn escape(text: &Source, index: usize, out: &mut String, in_class: bool) -> Result<usize, Refusal> {
    let Some(letter) = text.at(index + 1) else {
        return Err(Refusal::Invalid(
            "a pattern may not end in a backslash".to_owned(),
        ));
    };
    if let Some(members) = set(letter, in_class) {
        out.push_str(&members);
        return Ok(index + 2);
    }
    let simple = match (letter, in_class) {
        ('b', false) => Some(r"(?-u:\b)"),
        ('B', false) => Some(r"(?-u:\B)"),
        ('b', true) => Some(r"\x08"),
        ('n', _) => Some(r"\n"),
        ('r', _) => Some(r"\r"),
        ('t', _) => Some(r"\t"),
        ('f', _) => Some(r"\x0C"),
        ('v', _) => Some(r"\x0B"),
        ('0', _) if !text.at(index + 2).is_some_and(|c| c.is_ascii_digit()) => Some(r"\x00"),
        _ => None,
    };
    if let Some(simple) = simple {
        out.push_str(simple);
        return Ok(index + 2);
    }
    match letter {
        'x' => code_point(text, index, 2, out),
        'u' => code_point(text, index, 4, out),
        _ if letter.is_ascii_alphanumeric() => {
            Err(text.refuse(index, &format!("the escape \\{letter}")))
        }
        _ => {
            out.push_str(&regex::escape(&letter.to_string()));
            Ok(index + 2)
        }
    }
}

/// `\xHH` and `\uHHHH`; a lone surrogate or a short form has no Rust spelling.
fn code_point(
    text: &Source,
    index: usize,
    digits: usize,
    out: &mut String,
) -> Result<usize, Refusal> {
    let hex: String = (0..digits)
        .filter_map(|offset| text.at(index + 2 + offset))
        .collect();
    let value = (hex.len() == digits && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(&hex, 16).ok())
        .flatten()
        .and_then(char::from_u32);
    let Some(value) = value else {
        return Err(text.refuse(index, "an incomplete or surrogate code point escape"));
    };
    out.push_str(&format!(r"\x{{{:X}}}", u32::from(value)));
    Ok(index + 2 + digits)
}
