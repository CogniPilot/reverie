use crate::chat_message::trim;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;

const MAX_ICON_UNITS: usize = 16;
const MAX_ICON_GRAPHEMES: usize = 2;
const MAX_SYNOPSIS_UNITS: usize = 500;

pub fn synopsis(text: &[u16]) -> &[u16] {
    super::clip(text, MAX_SYNOPSIS_UNITS)
}

pub fn normalize_icon(raw: &[u16]) -> Option<&[u16]> {
    let text = trim(raw);
    let checked = trim_ascii_horizontal(raw);
    if text.len() > MAX_ICON_UNITS
        || char::decode_utf16(checked.iter().copied())
            .flatten()
            .any(hidden)
    {
        return None;
    }
    // Segment a display copy, then return the original code units, including lone surrogates.
    let display = String::from_utf16_lossy(text);
    (display.graphemes(true).take(MAX_ICON_GRAPHEMES + 1).count() <= MAX_ICON_GRAPHEMES)
        .then_some(text)
}

fn trim_ascii_horizontal(text: &[u16]) -> &[u16] {
    let is_horizontal = |unit: &u16| matches!(*unit, 0x0009 | 0x0020);
    let start = text
        .iter()
        .position(|unit| !is_horizontal(unit))
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|unit| !is_horizontal(unit))
        .map_or(start, |last| last + 1);
    &text[start..end]
}

fn hidden(character: char) -> bool {
    match character.general_category() {
        GeneralCategory::Control
        | GeneralCategory::LineSeparator
        | GeneralCategory::ParagraphSeparator => true,
        GeneralCategory::Format => !matches!(character, '\u{200d}' | '\u{e0020}'..='\u{e007f}'),
        _ => false,
    }
}

pub fn avatar_url(value: &[u16]) -> bool {
    let Ok(value) = String::from_utf16(value) else {
        return false;
    };
    let Some((id, revision)) = value
        .strip_prefix("/api/avatars/")
        .and_then(|rest| rest.split_once("?v="))
    else {
        return false;
    };
    valid_id(id)
        && (1..=16).contains(&revision.len())
        && revision.bytes().all(|byte| byte.is_ascii_digit())
}

fn valid_id(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}
