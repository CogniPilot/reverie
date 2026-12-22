//! Character rules for a single printable chat prompt.
use crate::chat_message::{trim, whitespace};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;

pub fn needs_escape(character: char) -> bool {
    if character.is_ascii() {
        return character.is_ascii_control();
    }
    matches!(
        character.general_category(),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    ) || matches!(character,
            '\u{00a0}' | '\u{034f}' | '\u{115f}' | '\u{1160}' | '\u{1680}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{2000}'..='\u{200a}' | '\u{201c}'..='\u{201f}' | '\u{202f}' | '\u{2033}' | '\u{205f}' | '\u{2800}'
            | '\u{3000}' | '\u{301d}'..='\u{301f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{ff02}' | '\u{ffa0}' | '\u{e0100}'..='\u{e01ef}')
}

pub fn emoji_glue(character: char, before: Option<char>, after: Option<char>) -> bool {
    match character {
        '\u{200d}' => before.is_some_and(pictographic) && after.is_some_and(pictographic),
        '\u{fe0f}' => before.is_some_and(pictographic),
        _ => false,
    }
}

fn pictographic(character: char) -> bool {
    // The Unicode GB11 rule joins a pictograph, ZWJ and known pictograph.
    // With no preceding context only a pictograph can make all three one cluster.
    let mut probe = String::with_capacity(11);
    probe.push(character);
    probe.push_str("\u{200d}🧪");
    probe.graphemes(true).nth(1).is_none()
}

/// Normalize trusted guidance after external fields have been quoted. Preserve
/// isolated ECMAScript space characters and lone UTF-16 surrogates as before.
pub fn flatten(text: &[u16]) -> Vec<u16> {
    const SPACE: u16 = b' ' as u16;
    let mut lines = Vec::with_capacity(text.len());
    let mut units = text.iter().copied().peekable();
    while let Some(unit) = units.next() {
        match unit {
            0x0a | 0x0d => {
                if unit == 0x0d && units.peek() == Some(&0x0a) {
                    units.next();
                }
                lines.extend([SPACE, b'/' as u16, SPACE]);
            }
            0..=0x1f | 0x7f => lines.push(SPACE),
            _ => lines.push(unit),
        }
    }
    let text = trim(&lines);
    let mut result = Vec::with_capacity(text.len());
    let mut spaces = None;
    for &unit in text {
        if whitespace(unit) {
            spaces = Some(spaces.map_or(unit, |_| SPACE));
        } else {
            result.extend(spaces.take());
            result.push(unit);
        }
    }
    result
}
