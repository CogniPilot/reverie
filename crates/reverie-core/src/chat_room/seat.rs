//! What a room view shows of a member besides its stored seat.
use crate::chat_message::{trim, whitespace};

const MAX_NAME_UNITS: usize = 100;
const FNV_OFFSET: u32 = 2_166_136_261;
const FNV_PRIME: u32 = 16_777_619;
/// The most 'doing' cards a member shows.
pub const FOCUS_CARDS: usize = 3;
const FOCUS_TITLE_CHARS: usize = 120;
const ELLIPSIS: u16 = 0x2026;

/// A name fit to show: control, zero-width and bidirectional-override characters and
/// whitespace runs become one space, the ends are trimmed, and at most 100 code units stay.
pub fn display_name(raw: &[u16]) -> Vec<u16> {
    let mut name = Vec::with_capacity(raw.len());
    for unit in raw.iter().copied() {
        if hidden(unit) || whitespace(unit) {
            if name.last() != Some(&0x20) {
                name.push(0x20);
            }
        } else {
            name.push(unit);
        }
    }
    let shown = trim(&name);
    shown[..shown.len().min(MAX_NAME_UNITS)].to_vec()
}

fn hidden(unit: u16) -> bool {
    matches!(
        unit,
        0x0000..=0x001f | 0x007f..=0x009f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069
    )
}

/// The accent hue (0 to 359) every view derives from a session ID.
pub fn accent_hue(session: &[u16]) -> u16 {
    let hash = session.iter().fold(FNV_OFFSET, |hash, unit| {
        (hash ^ u32::from(*unit)).wrapping_mul(FNV_PRIME)
    });
    (hash % 360) as u16
}

/// A card title as a member shows it: at most 120 characters, the last an ellipsis when cut.
pub fn focus_title(title: &[u16]) -> Vec<u16> {
    let mut ends = Vec::new();
    let mut end = 0;
    for character in char::decode_utf16(title.iter().copied()) {
        end += character.map_or(1, char::len_utf16);
        ends.push(end);
    }
    if ends.len() <= FOCUS_TITLE_CHARS {
        return title.to_vec();
    }
    let mut cut = title[..ends[FOCUS_TITLE_CHARS - 2]].to_vec();
    cut.push(ELLIPSIS);
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn a_shown_name_drops_hidden_characters_and_keeps_a_hundred_units() {
        assert_eq!(
            display_name(&units(" \u{202e}Ada\u{200b}\t\n Lovelace\u{0007} ")),
            units("Ada Lovelace")
        );
        assert!(display_name(&units("\u{200b}\u{2066} \u{feff}")).is_empty());
        let long = units(&format!("{} tail", "n".repeat(99)));
        let shown = display_name(&long);
        assert_eq!(shown.len(), 100);
        assert_eq!(shown[99], 0x20);
    }

    #[test]
    fn the_accent_hue_is_the_consoles_hash_of_the_session_id() {
        // Values computed by the console's `accentHue`.
        for (session, hue) in [
            ("", 61),
            ("a", 340),
            ("private", 116),
            ("0000002d-0035-4000-8000-000000000047", 46),
            ("00000038-0043-4000-8000-000000000060", 15),
        ] {
            assert_eq!(accent_hue(&units(session)), hue, "{session}");
        }
    }

    #[test]
    fn a_long_card_title_is_cut_by_characters_and_ends_with_an_ellipsis() {
        let exact = units(&"t".repeat(120));
        assert_eq!(focus_title(&exact), exact);
        let long = units(&format!("{}🌱tail", "t".repeat(118)));
        let cut = focus_title(&long);
        assert_eq!(cut, units(&format!("{}🌱…", "t".repeat(118))));
        let mut unpaired = units(&"t".repeat(119));
        unpaired.extend([0xd83c, 0x0041]);
        let cut = focus_title(&unpaired);
        assert_eq!(cut.len(), 120);
        assert_eq!(cut[119], ELLIPSIS);
    }
}
