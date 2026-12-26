//! Interpret the visible provider dialog before an approval can be answered.
use super::{CLAUDE_BUSY, pattern, strip_ansi_units};
use crate::chat_message::{WHITESPACE_PATTERN, trim, whitespace};
use regex_lite::Regex;
use std::{borrow::Cow, sync::LazyLock};

mod dispatch;
mod inbox;
pub use dispatch::Answer;
pub use inbox::{Inbox, Prompt, Resolution};

const MAX_CONTEXT_UNITS: usize = 4000;
const MAX_CONTEXT_LINES: usize = 30;
const MAX_OPTION_LABEL_UNITS: usize = 120;
const MAX_OPTION_GAP: usize = 3;

static CURSOR: LazyLock<Regex> = LazyLock::new(|| pattern(r"\x1b\[(?:[0-9]+(?:;([0-9]+))?)?[Hf]"));
static OPTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"\A[{space}]*(?:❯[{space}]*)?([0-9])[.)][{space}]+([^\r\n\u{{2028}}\u{{2029}}]+)\z",
        space = WHITESPACE_PATTERN
    ))
    .expect("static approval option pattern")
});

#[derive(Debug, Eq, PartialEq)]
pub struct Choice {
    pub number: u8,
    pub label: Vec<u16>,
}

pub enum Observation {
    Keep,
    Gone,
    Dialog {
        context: Vec<u16>,
        choices: Vec<Choice>,
    },
}

/// A new frame without choices is conclusive only if a dialog was previously
/// seen or the provider's running-turn indicator is now visible.
pub fn inspect(raw: &[u16], saw_choices: bool) -> Observation {
    let Some(context) = normalize_capture(raw) else {
        return Observation::Keep;
    };
    if let Some(choices) = dialog_choices(&context) {
        return Observation::Dialog { context, choices };
    }
    if saw_choices || working(&context) {
        Observation::Gone
    } else {
        Observation::Keep
    }
}

pub fn normalize_capture(raw: &[u16]) -> Option<Vec<u16>> {
    let positioned = cursor_rows(raw);
    let plain = strip_ansi_units(&positioned);
    let lines: Vec<_> = plain
        .split(|&unit| unit == u16::from(b'\n'))
        .map(trim_end)
        .collect();
    let first = lines.iter().position(|line| !line.is_empty())?;
    let end = lines.iter().rposition(|line| !line.is_empty())? + 1;
    let start = first.max(end.saturating_sub(MAX_CONTEXT_LINES));
    let text = lines[start..end].join(&u16::from(b'\n'));
    Some(text[text.len().saturating_sub(MAX_CONTEXT_UNITS)..].to_vec())
}

fn trim_end(line: &[u16]) -> &[u16] {
    let end = line
        .iter()
        .rposition(|&unit| !whitespace(unit))
        .map_or(0, |index| index + 1);
    &line[..end]
}

fn cursor_rows(raw: &[u16]) -> Cow<'_, [u16]> {
    if !raw.contains(&0x1b) {
        return Cow::Borrowed(raw);
    }
    let text = String::from_utf16_lossy(raw);
    let mut output = Vec::with_capacity(raw.len());
    let (mut byte, mut unit) = (0, 0);
    for parts in CURSOR.captures_iter(&text) {
        let sequence = parts.get(0).expect("complete match");
        let next = unit + text[byte..sequence.start()].encode_utf16().count();
        output.extend_from_slice(&raw[unit..next]);
        let separator = if parts.get(1).is_none_or(|col| col.as_str() == "1") {
            b'\n'
        } else {
            b' '
        };
        output.push(u16::from(separator));
        unit = next + sequence.as_str().encode_utf16().count();
        byte = sequence.end();
    }
    output.extend_from_slice(&raw[unit..]);
    Cow::Owned(output)
}

pub fn dialog_choices(context: &[u16]) -> Option<Vec<Choice>> {
    let mut runs = Runs::default();
    for line in context.split(|&unit| unit == u16::from(b'\n')) {
        runs.observe(choice(line));
    }
    runs.commit();
    runs.complete
}

fn choice(line: &[u16]) -> Option<Choice> {
    let text = String::from_utf16_lossy(line);
    let found = OPTION.captures(&text)?;
    let number = found.get(1)?.as_str().parse().ok()?;
    let label = found.get(2)?;
    let start = text[..label.start()].encode_utf16().count();
    let end = start + label.as_str().encode_utf16().count();
    let label = trim(&line[start..end]);
    Some(Choice {
        number,
        label: label[..label.len().min(MAX_OPTION_LABEL_UNITS)].to_vec(),
    })
}

#[derive(Default)]
struct Runs {
    complete: Option<Vec<Choice>>,
    current: Vec<Choice>,
    gap: usize,
}

impl Runs {
    fn observe(&mut self, found: Option<Choice>) {
        match found {
            Some(choice) if usize::from(choice.number) == self.current.len() + 1 => {
                self.current.push(choice);
                self.gap = 0;
            }
            Some(choice) if choice.number == 1 => {
                self.commit();
                self.current.push(choice);
            }
            _ if !self.current.is_empty() => {
                self.gap += 1;
                if self.gap > MAX_OPTION_GAP {
                    self.commit();
                }
            }
            _ => {}
        }
    }

    fn commit(&mut self) {
        if (2..=6).contains(&self.current.len()) {
            self.complete = Some(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
        self.gap = 0;
    }
}

fn working(context: &[u16]) -> bool {
    if String::from_utf16_lossy(context).contains("esc to interrupt") {
        return true;
    }
    let spaces: Vec<_> = context
        .iter()
        .map(|&unit| {
            if whitespace(unit) {
                u16::from(b' ')
            } else {
                unit
            }
        })
        .collect();
    CLAUDE_BUSY.is_match(&String::from_utf16_lossy(&spaces))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn capture_keeps_the_last_complete_dialog_and_utf16_limits() {
        let capture = format!(
            "\x1b[2;1H1. First\x1b[3;1H2. Second\x1b[7;1H❯ 1. {}🍋\x1b[8;1H2. No",
            "a".repeat(119)
        );
        let context = normalize_capture(&units(&capture)).unwrap();
        let choices = dialog_choices(&context).unwrap();
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].label.len(), 120);
        assert_eq!(choices[0].label[119], 0xd83c);
        assert_eq!(choices[1].label, units("No"));
    }

    #[test]
    fn only_positive_evidence_can_clear_a_dialog() {
        assert!(matches!(inspect(&[], true), Observation::Keep));
        assert!(matches!(
            inspect(&units("ESC TO INTERRUPT"), false),
            Observation::Keep
        ));
        assert!(matches!(
            inspect(&units("Running…\u{a0}(3s"), false),
            Observation::Gone
        ));
        assert!(matches!(
            inspect(&units("plain frame"), true),
            Observation::Gone
        ));
        assert!(matches!(
            inspect(&units("1. Yes\n2. No"), true),
            Observation::Dialog { .. }
        ));
    }
}
