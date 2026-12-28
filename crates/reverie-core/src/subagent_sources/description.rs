//! Display policy for parent tasks, sidecars and the first observed prompt.
//! The console measures titles in UTF-16 units, including unpaired surrogates.
use super::Text;
use crate::chat_message::{trim, whitespace};

const LIMIT: usize = 45;
const SPACE: u16 = b' ' as u16;

fn starts(text: &[u16], ascii: &str) -> bool {
    text.len() >= ascii.len()
        && text.iter().zip(ascii.bytes()).all(|(&unit, byte)| {
            unit == u16::from(byte) || unit == u16::from(byte.to_ascii_uppercase())
        })
}

pub fn internal(text: &[u16]) -> bool {
    if text.is_empty() {
        return false;
    }
    let bracketless = text.strip_prefix(&[u16::from(b'[')]).unwrap_or(text);
    text.len() < 5
        || starts(bracketless, "suggestion mode")
        || starts(text, "suggest what user might")
        || (text.len() == 6 && starts(text, "prompt"))
        || (starts(text, "a") && whitespace(text[1]) && starts(&text[2..], "prompt"))
        || text.windows(7).any(|part| starts(part, "aprompt"))
}

fn trailing(mut title: &[u16], colon: bool) -> Text {
    while let Some((&unit, rest)) = title.split_last() {
        if !(whitespace(unit) || matches!(unit, 33 | 44 | 46 | 63) || (colon && unit == 58)) {
            break;
        }
        title = rest;
    }
    title.to_vec()
}

// Each pass consumes both surrounding spaces, as in the original non-overlapping
// phrase replacements. Do not normalize the user's other whitespace or Unicode.
fn replace_phrases(title: &mut Text, phrases: &[&str], separator: &[u16]) {
    let mut read = 0;
    let mut write = 0;
    while read < title.len() {
        if title[read] == SPACE
            && let Some(phrase) = phrases.iter().find(|phrase| starts(&title[read..], phrase))
        {
            read += phrase.len();
            title[write..write + separator.len()].copy_from_slice(separator);
            write += separator.len();
        } else {
            title[write] = title[read];
            read += 1;
            write += 1;
        }
    }
    title.truncate(write);
}

fn condense(text: &[u16]) -> Text {
    let lead = [
        "please ",
        "i need you to ",
        "i want you to ",
        "can you ",
        "could you ",
    ];
    let mut title = if let Some(prefix) = lead.iter().find(|prefix| starts(text, prefix)) {
        text[prefix.len() - 1..].to_vec()
    } else {
        text.to_vec()
    };
    replace_phrases(&mut title, &[" the ", " a ", " an "], &[SPACE]);
    replace_phrases(
        &mut title,
        &[
            " in the ",
            " at the ",
            " on the ",
            " to the ",
            " for the ",
            " of the ",
            " with the ",
            " from the ",
            " by the ",
        ],
        &[SPACE],
    );
    replace_phrases(
        &mut title,
        &[" including ", " related to ", " regarding ", " about "],
        &[58, SPACE],
    );
    for unit in &mut title {
        if *unit == u16::from(b'"') {
            *unit = SPACE;
        }
    }
    title.dedup_by(|a, b| *a == SPACE && *b == SPACE);
    title
}

pub fn prompt_title(prompt: &[u16]) -> Text {
    let first = trim(prompt.split(|&unit| unit == 10).next().unwrap_or_default());
    if first.len() <= LIMIT {
        return trailing(first, false);
    }
    let condensed = condense(first);
    let title = trim(&condensed);
    if title.len() <= LIMIT {
        return trailing(title, true);
    }
    // Prefer a natural break after at least twenty units. A JavaScript dot
    // cannot cross a line terminator, even an embedded U+2028.
    for (index, unit) in title.iter().take(LIMIT + 1).enumerate() {
        if matches!(unit, 10 | 13 | 0x2028 | 0x2029) {
            break;
        }
        if index >= 20 && matches!(unit, 44 | 45 | 58) {
            return trim(&title[..index]).to_vec();
        }
    }
    let prefix = &title[..LIMIT];
    let end = prefix
        .iter()
        .rposition(|&unit| unit == SPACE)
        .filter(|&index| index > 20);
    trailing(&prefix[..end.unwrap_or(LIMIT)], true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Text {
        value.encode_utf16().collect()
    }

    #[test]
    fn preserve_internal_prompt_boundaries_and_missing_descriptions() {
        for name in [
            "🚀🚀",
            "[SUGGESTION MODE]",
            "Suggest what User Might do",
            "XAPromptY",
            "a\u{feff}prompt",
            "PrOmPt",
        ] {
            assert!(internal(&text(name)), "{name}");
        }
        for name in [
            "",
            "🚀🚀x",
            "a  prompt",
            "choose a prompt",
            "prompts",
            " [suggestion mode]",
        ] {
            assert!(!internal(&text(name)), "{name}");
        }
    }

    #[test]
    fn preserve_sentence_and_word_breaks_in_utf16() {
        for (prompt, expected) in [
            ("  Check the status,?!\nIgnore me", "Check the status"),
            ("Heading:", "Heading:"),
            (
                "Please check the \"workspace\" regarding the user session",
                "check workspace : user session",
            ),
            (
                "Review terminal scheduling: confirm ordered acknowledgements",
                "Review terminal scheduling",
            ),
            (
                "Verify all running sessions and inspect verylargefilenames",
                "Verify all running sessions and inspect",
            ),
        ] {
            assert_eq!(prompt_title(&text(prompt)), text(expected), "{prompt}");
        }
        let mut prompt = vec![0xd800; LIMIT + 1];
        prompt[1] = 0xdc01;
        assert_eq!(prompt_title(&prompt), prompt[..LIMIT]);
    }
}
