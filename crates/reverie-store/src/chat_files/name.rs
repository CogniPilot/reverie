//! The console's naming rules for rooms, stored files and emotes.
use regex::Regex;
use std::sync::LazyLock;

/// The longest stored display name, in UTF-16 code units as the console counts them.
const MAX_NAME_UNITS: usize = 120;
/// The longest stored content type, in UTF-16 code units.
const MAX_TYPE_UNITS: usize = 100;

static UNSAFE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}._ \-]").expect("constant attachment name pattern"));

/// A room whose id can name a folder: 1 to 64 ASCII letters, digits or hyphens.
pub(super) fn is_room(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// An emote name: 2 to 32 lowercase ASCII letters, digits or underscores.
pub fn is_emote_name(name: &str) -> bool {
    (2..=32).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The start of `text` that fits in `units` UTF-16 code units, never splitting a character.
fn within_units(text: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, character) in text.char_indices() {
        used += character.len_utf16();
        if used > units {
            return &text[..at];
        }
    }
    text
}

/// A display and disk-safe file name: no path parts, no control characters, bounded.
pub fn safe_file_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let printable = last
        .chars()
        .filter(|character| !matches!(character, '\0'..='\x1f' | '\x7f'))
        .collect::<String>();
    let replaced = UNSAFE.replace_all(&printable, "_");
    let name = within_units(
        replaced.trim_start_matches('.').trim_matches(' '),
        MAX_NAME_UNITS,
    );
    if name.is_empty() {
        "file".to_owned()
    } else {
        name.to_owned()
    }
}

/// The content type as it is stored: lowercased and bounded, or the console's default.
pub(super) fn stored_type(raw: &str) -> String {
    let kind = if raw.is_empty() {
        "application/octet-stream"
    } else {
        raw
    };
    within_units(&kind.to_lowercase(), MAX_TYPE_UNITS).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_lose_paths_controls_and_leading_dots_as_in_the_console() {
        for (raw, safe) in [
            ("report.pdf", "report.pdf"),
            ("/etc/passwd", "passwd"),
            (r"C:\Users\me\notes v2.txt", "notes v2.txt"),
            ("..\\..\\.env", "env"),
            ("a\u{0}b\u{1f}c\u{7f}.txt", "abc.txt"),
            ("été 日本語 №5.png", "été 日本語 _5.png"),
            ("semi;colon&amp<tag>.sh", "semi_colon_amp_tag_.sh"),
            ("  spaced  ", "spaced"),
            ("…", "_"),
            ("", "file"),
            ("...", "file"),
            ("dir/", "file"),
            ("tab\tname", "tabname"),
            ("emoji😀.gif", "emoji_.gif"),
        ] {
            assert_eq!(safe_file_name(raw), safe, "{raw:?}");
        }
    }

    #[test]
    fn file_names_are_bounded_in_utf16_units_without_splitting_a_character() {
        assert_eq!(safe_file_name(&"a".repeat(300)).len(), 120);
        let astral = "𠀀".repeat(61);
        let name = safe_file_name(&astral);
        assert_eq!(name.chars().count(), 60);
        assert_eq!(name.encode_utf16().count(), 120);
        // The console trims before it cuts, so a space left at the cut stays.
        let cut = format!("{} b", "a".repeat(119));
        assert_eq!(safe_file_name(&cut), format!("{} ", "a".repeat(119)));
    }

    #[test]
    fn room_and_emote_names_follow_the_console_patterns() {
        for id in ["general", "A-1", &"a".repeat(64)] {
            assert!(is_room(id), "{id}");
        }
        for id in ["", "a_b", "a/b", "..", "ü", &"a".repeat(65)] {
            assert!(!is_room(id), "{id}");
        }
        for name in ["ok", "party_parrot", "a1", &"a".repeat(32)] {
            assert!(is_emote_name(name), "{name}");
        }
        for name in ["a", "Party", "a-b", "a b", "é1", &"a".repeat(33)] {
            assert!(!is_emote_name(name), "{name}");
        }
    }

    #[test]
    fn stored_types_are_lowercased_bounded_and_defaulted() {
        assert_eq!(stored_type("Image/PNG"), "image/png");
        assert_eq!(stored_type(""), "application/octet-stream");
        assert_eq!(stored_type(&"X".repeat(150)), "x".repeat(100));
    }
}
