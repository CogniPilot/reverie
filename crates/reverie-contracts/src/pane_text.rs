//! JSON-quoted, code-point-bounded text for chat prompts and terminal views.
use crate::js_json;
use reverie_core::pane_text::{emoji_glue, needs_escape};
use std::fmt::Write as _;

#[derive(Clone, Copy)]
pub enum Style {
    Pane,
    Strict,
}

pub fn char_end(text: &[u16], count: usize) -> usize {
    char::decode_utf16(text.iter().copied())
        .take(count)
        .map(|decoded| decoded.map_or(1, char::len_utf16))
        .sum()
}

pub fn quote(text: &[u16], count: usize, style: Style) -> String {
    let end = char_end(text, count);
    quote_slice(&text[..end], end < text.len(), style)
}

/// Preserve slice semantics for the existing JavaScript adapter's numeric cap.
pub fn quote_javascript(text: &[u16], max: f64) -> String {
    if max < 0.0 {
        let len = char::decode_utf16(text.iter().copied()).count();
        let count = if max.trunc() == 0.0 {
            0
        } else {
            len.saturating_sub((-max) as usize)
        };
        return quote_slice(&text[..char_end(text, count)], true, Style::Pane);
    }
    let count = if max.is_nan() {
        usize::MAX
    } else {
        max as usize
    };
    quote(text, count, Style::Pane)
}

fn quote_slice(text: &[u16], abbreviated: bool, style: Style) -> String {
    let mut json = String::new();
    js_json::quote(&mut json, text);
    if abbreviated {
        json.pop();
        json.push_str("…\"");
    }
    let mut output = String::with_capacity(json.len());
    let mut characters = json.chars().peekable();
    let mut before = None;
    while let Some(character) = characters.next() {
        if needs_escape(character)
            && !(matches!(style, Style::Pane)
                && emoji_glue(character, before, characters.peek().copied()))
        {
            for code in character.encode_utf16(&mut [0; 2]) {
                let _ = write!(output, "\\u{code:04x}");
            }
        } else {
            output.push(character);
        }
        before = Some(character);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_retains_utf16_boundaries_and_only_keeps_pane_emoji_glue() {
        let mut units: Vec<_> = "💻\u{200d}🧪x\u{fe0f}\n\u{202e}".encode_utf16().collect();
        units.push(0xd800);
        assert_eq!(quote(&units, 3, Style::Pane), "\"💻\u{200d}🧪…\"");
        assert_eq!(quote(&units, 3, Style::Strict), "\"💻\\u200d🧪…\"");
        assert_eq!(
            quote(&units, 8, Style::Pane),
            "\"💻\u{200d}🧪x\\ufe0f\\n\\u202e\\ud800\""
        );
        assert_eq!(quote_javascript(&units, -0.5), "\"…\"");
        assert_eq!(
            quote_javascript(&[b'a' as u16, b'b' as u16], -1.0),
            "\"a…\""
        );
    }
}
