//! Text helpers that read a pane capture the way the TypeScript detectors do.
//!
//! The detectors being replaced run on JavaScript strings, so "whitespace", "trim" and
//! "length" mean what they mean there: the ECMAScript white space and line terminator set,
//! and UTF-16 code units. Using Rust's own notions would move verdicts on rows that carry
//! a no-break space (Claude draws one after `❯`) or a byte-order mark.
use regex::Regex;
use reverie_core::terminal_composer::js_space;
use std::{borrow::Cow, sync::LazyLock};

pub use reverie_core::terminal_composer::strip_ansi;

/// The ECMAScript `\s` set as a class body, for building patterns by hand.
pub const JS_SPACE_CLASS: &str = r"\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// Charset selections (`ESC ( B`) that tmux emits around styled runs and `strip_ansi` keeps.
static CHARSET_SELECT: LazyLock<Regex> = LazyLock::new(|| built(r"\x1b[()][AB0]"));
static SPACE_RUN: LazyLock<Regex> = LazyLock::new(|| built(&format!("[{JS_SPACE_CLASS}]+")));

/// Compile one of this crate's own patterns. They are constants, so failure is a bug.
pub(crate) fn built(source: &str) -> Regex {
    Regex::new(source).unwrap_or_else(|error| panic!("built-in screen pattern {source:?}: {error}"))
}

/// Drop escapes and charset selections, as every first-run screen reader does.
pub fn plain_screen(text: &str) -> String {
    CHARSET_SELECT
        .replace_all(&strip_ansi(text), "")
        .into_owned()
}

/// A screen or PTY chunk normalized for phrase matching: escapes dropped, every white
/// space run removed, lowercased.
pub fn compact_screen_text(text: &str) -> String {
    SPACE_RUN
        .replace_all(&plain_screen(text), "")
        .to_lowercase()
}

/// `String.prototype.trimEnd`.
pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(js_space)
}

/// `String.prototype.trim`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(js_space)
}

/// Collapse every white space run to one space, as `replace(/\s+/g, ' ')` does.
pub fn collapse_space(text: &str) -> Cow<'_, str> {
    SPACE_RUN.replace_all(text, " ")
}

/// Whether a row starts with ECMAScript white space (`/^\s/`).
pub fn starts_with_space(row: &str) -> bool {
    row.chars().next().is_some_and(js_space)
}

/// Length in UTF-16 code units, which is what `.length` counts.
pub fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(0, limit)` in UTF-16 units. A cut through a surrogate pair keeps the whole
/// character out rather than leaving half of it, which JavaScript would.
pub fn take_units(text: &str, limit: usize) -> &str {
    let mut used = 0;
    for (index, character) in text.char_indices() {
        used += character.len_utf16();
        if used > limit {
            return &text[..index];
        }
    }
    text
}

/// Rows of a stripped capture, each without trailing white space, blank ones dropped.
pub fn filled_rows(text: &str) -> Vec<String> {
    strip_ansi(text)
        .split('\n')
        .map(|row| trim_end(row).to_owned())
        .filter(|row| !row.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacts_like_the_typescript_reader() {
        let text = "\x1b[1mYes,\x1b(B I\u{a0}trust\n this  folder\u{feff}";
        assert_eq!(compact_screen_text(text), "yes,itrustthisfolder");
    }

    #[test]
    fn trims_javascript_white_space_only() {
        assert_eq!(trim_end("model \u{a0}\u{feff}"), "model");
        assert_eq!(trim_end("model\u{85}"), "model\u{85}");
        assert_eq!(trim(" \u{3000}x "), "x");
    }

    #[test]
    fn counts_and_cuts_utf16_units() {
        assert_eq!(units("a😀"), 3);
        assert_eq!(take_units("a😀b", 2), "a");
        assert_eq!(take_units("a😀b", 3), "a😀");
        assert_eq!(take_units("abc", 10), "abc");
    }

    #[test]
    fn keeps_filled_rows() {
        assert_eq!(filled_rows("a  \n\n \x1b[0m\nb"), ["a", "b"]);
    }
}
