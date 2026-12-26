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

/// Exactly one emoji, as a reaction must be: a single grapheme that is pictographic (with any variation
/// selector, skin tone or joined sequence inside it), a flag (two regional indicators), or a keycap (a digit,
/// `#` or `*`, an optional variation selector, then U+20E3). Plain letters are never a reaction.
pub fn reaction_emoji(raw: &[u16]) -> bool {
    let units = trim(raw);
    let Ok(text) = String::from_utf16(units) else {
        return false;
    };
    let mut graphemes = text.graphemes(true);
    if graphemes.next().is_none() || graphemes.next().is_some() {
        return false;
    }
    text.chars().any(extended_pictographic) || flag(&text) || keycap(&text)
}

/// Whether a character has Unicode's Extended_Pictographic property. The segmentation tables hold the
/// property but do not expose it; grapheme rule GB11 reads it: a zero width joiner binds a following
/// character to a preceding pictograph only when that character is a pictograph too. Comparing with a
/// letter before the joiner rules out the characters that bind to anything (extenders and spacing marks).
fn extended_pictographic(character: char) -> bool {
    let joined = |first: char| {
        let text = [first, '\u{200d}', character].iter().collect::<String>();
        text.graphemes(true).count() == 1
    };
    joined('\u{1f600}') && !joined('a')
}

fn flag(text: &str) -> bool {
    let regional = |character: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&character);
    let mut characters = text.chars();
    matches!(
        (characters.next(), characters.next(), characters.next()),
        (Some(first), Some(second), None) if regional(first) && regional(second)
    )
}

fn keycap(text: &str) -> bool {
    let mut characters = text.chars();
    let Some(base) = characters.next() else {
        return false;
    };
    let rest = characters.as_str();
    (base.is_ascii_digit() || base == '#' || base == '*')
        && (rest == "\u{20e3}" || rest == "\u{fe0f}\u{20e3}")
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

#[cfg(test)]
mod tests {
    use super::reaction_emoji;

    fn accepts(text: &str) -> bool {
        reaction_emoji(&text.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn one_emoji_flag_or_keycap_is_a_reaction() {
        for text in [
            "👍",
            " 👍 ",
            "❤️",
            "☀",
            "👍🏽",
            "👩‍💻",
            "🏳️‍🌈",
            "🇺🇸",
            "1️⃣",
            "#⃣",
            "©",
        ] {
            assert!(accepts(text), "{text:?}");
        }
    }

    #[test]
    fn letters_marks_and_two_emoji_are_not() {
        for text in [
            "",
            " ",
            "a",
            "ok",
            "1",
            "#",
            "👍👍",
            "🇺",
            "🇺🇸🇺",
            "a\u{200d}",
            "\u{301}",
            "1\u{20e3}x",
            "★",
        ] {
            assert!(!accepts(text), "{text:?}");
        }
    }
}
