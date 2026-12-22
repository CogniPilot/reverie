//! Distinguish submitted Claude turns and provider errors from the live composer.
use crate::{
    chat_message::{WHITESPACE_PATTERN, trim, whitespace},
    terminal_composer::{MAX_SCREEN_UNITS, strip_ansi_units},
};
use regex_lite::Regex;
use std::sync::LazyLock;

const PROMPT: u16 = '❯' as u16;
const ERROR_ROW: u16 = '⎿' as u16;
const TOOL: u16 = '●' as u16;
const ANSWER: u16 = '⏺' as u16;
const STATUS: u16 = '✻' as u16;
const RULE: [u16; 3] = ['─' as u16, '━' as u16, '═' as u16];

#[derive(Clone, Copy)]
pub enum ProviderError {
    PromptTooLong,
    UsageLimit,
    ApiError,
    AccountRefused,
}

impl ProviderError {
    pub fn code(self) -> &'static str {
        match self {
            Self::PromptTooLong => "prompt-too-long",
            Self::UsageLimit => "usage-limit",
            Self::ApiError => "api-error",
            Self::AccountRefused => "account-refused",
        }
    }
}

pub struct PaneTurn {
    pub prompt: Vec<u16>,
    pub errors: Vec<ProviderError>,
    pub acted: bool,
    pub error_rows: Vec<Vec<u16>>,
}

static TURN_ERRORS: LazyLock<[(Regex, ProviderError); 3]> = LazyLock::new(|| {
    use ProviderError::{ApiError, PromptTooLong, UsageLimit};
    [
        (pattern(r"\bprompt is too long\b"), PromptTooLong),
        (
            pattern(
                r"\b(?:hit|reached)\s+your\s+(?:\w+\s+)?limit\b|\blimit\s+reached\b|\bout\s+of\s+extra\s+usage\b",
            ),
            UsageLimit,
        ),
        (pattern(r"\bAPI\s+Error\b"), ApiError),
    ]
});

static ACCOUNT_ERRORS: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
    [
        (
            pattern(
                r"\b(?:account|organi[sz]ation|workspace)\b[^\n]{0,40}\b(?:disabled|suspended|deactivated|banned|terminated)\b",
            ),
            "the provider reports the account disabled or suspended",
        ),
        (
            pattern(
                r"\b(?:subscription|plan)\b[^\n]{0,40}\b(?:expired|lapsed|ended|cancell?ed|not active|inactive)\b|\bno active subscription\b",
            ),
            "the provider reports the subscription is not active",
        ),
        (
            pattern(r"\bcredit balance is too low\b"),
            "the provider asks for credit, which the office never buys",
        ),
        (
            pattern(r"\bAPI Error:?\s*403\b|\bpermission_error\b|\b403 Forbidden\b"),
            "the provider refuses use of the account (403)",
        ),
    ]
});

fn pattern(source: &str) -> Regex {
    let source = source.replace(r"\s", &format!("[{WHITESPACE_PATTERN}]"));
    Regex::new(&format!("(?i){source}")).expect("static Claude turn pattern")
}

fn matching_text(text: impl Iterator<Item = u16>) -> String {
    // The original expressions count UTF-16 units. Each surrogate acts as
    // one non-word character and the caller retains the actual code units.
    text.map(|unit| char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

pub fn account_refusal(text: &[u16]) -> Option<&'static str> {
    refusal(&matching_text(text.iter().copied()))
}

fn refusal(text: &str) -> Option<&'static str> {
    ACCOUNT_ERRORS
        .iter()
        .find_map(|(pattern, reason)| pattern.is_match(text).then_some(*reason))
}

fn classify(rows: &[Vec<u16>]) -> Vec<ProviderError> {
    if rows.is_empty() {
        return Vec::new();
    }
    let text = matching_text(rows.join(&10).into_iter());
    let mut errors: Vec<_> = TURN_ERRORS
        .iter()
        .filter_map(|(pattern, kind)| pattern.is_match(&text).then_some(*kind))
        .collect();
    if refusal(&text).is_some() {
        errors.push(ProviderError::AccountRefused);
    }
    errors
}

/// Submitted prompts end at the next Claude glyph at column zero.
pub fn pane_turns(screen: &[u16], glyph: &[u16]) -> Vec<PaneTurn> {
    if glyph != [PROMPT] || screen.len() > MAX_SCREEN_UNITS {
        return Vec::new();
    }
    let visible = strip_ansi_units(screen);
    let rows: Vec<_> = visible.split(|&unit| unit == 10).collect();
    let starts: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| (row.first() == Some(&PROMPT)).then_some(index))
        .collect();
    starts
        .windows(2)
        .map(|span| turn(&rows[span[0]..span[1]]))
        .collect()
}

fn turn(rows: &[&[u16]]) -> PaneTurn {
    let mut body = false;
    let mut acted = false;
    let mut error_rows = Vec::new();
    let mut prompt = Vec::new();
    append_prompt(&mut prompt, trim(&rows[0][1..]));
    for row in rows[1..].iter().copied().map(trim) {
        if row.first().is_some_and(|unit| RULE.contains(unit)) {
            continue;
        }
        body |= matches!(
            row.first(),
            None | Some(&(ERROR_ROW | TOOL | ANSWER | STATUS))
        );
        if body {
            acted |= matches!(row.first(), Some(&(TOOL | ANSWER)));
            if row.first() == Some(&ERROR_ROW) {
                error_rows.push(trim(&row[1..]).to_vec());
            }
        } else {
            append_prompt(&mut prompt, row);
        }
    }
    PaneTurn {
        prompt,
        errors: classify(&error_rows),
        acted,
        error_rows,
    }
}

fn append_prompt(prompt: &mut Vec<u16>, row: &[u16]) {
    for word in row
        .split(|&unit| whitespace(unit))
        .filter(|word| !word.is_empty())
    {
        if !prompt.is_empty() {
            prompt.push(32);
        }
        prompt.extend_from_slice(word);
    }
}

pub fn failed_at_once(acted: bool, has_errors: bool) -> bool {
    has_errors && !acted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_lone_units_across_style_changes_and_classifies_only_error_rows() {
        let screen: Vec<_> = "\x1b[1m❯\x1b[0m a"
            .encode_utf16()
            .chain([0xd800])
            .chain(
                "\u{feff}b\n  ● account suspended\n❯ ask\n  ⎿ API Error: 403\n❯ draft"
                    .encode_utf16(),
            )
            .collect();
        let turns = pane_turns(&screen, &[PROMPT]);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].prompt, [97, 0xd800, 32, 98]);
        assert!(turns[0].errors.is_empty());
        assert!(turns[0].acted);
        assert_eq!(
            turns[1]
                .errors
                .iter()
                .map(|kind| kind.code())
                .collect::<Vec<_>>(),
            ["api-error", "account-refused"]
        );
        assert!(failed_at_once(turns[1].acted, !turns[1].errors.is_empty()));
    }

    #[test]
    fn refusal_distance_uses_code_units() {
        let make = |units: usize| format!("account {} suspended", "🥾".repeat(units));
        assert!(account_refusal(&make(19).encode_utf16().collect::<Vec<_>>()).is_some());
        assert!(account_refusal(&make(20).encode_utf16().collect::<Vec<_>>()).is_none());
    }
}
