use super::{Indicator, MINUTE};
use crate::chat_message::WHITESPACE_PATTERN;
use crate::terminal_composer::{
    self as composer, PromptEvidence, admission, claude_background_composer, claude_working_line,
    js_space, strip_ansi,
};
use regex_lite::{Captures, Regex};
use std::sync::LazyLock;

const INDICATOR_ROWS: usize = 15;
static GOAL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)◎\s*/goal\s+(?:active|paused)\b(?:\s*\(([0-9]+)\s*([smhd]))?"));
static LOST_TO_SIGN_IN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"Goal\s+cleared\s+after\s+an\s+unrecoverable\s+error\s+\(authentication\s+failed\)")
});
static SET_ECHO: LazyLock<Regex> = LazyLock::new(|| pattern(r"Goal\s+set:"));

fn pattern(pattern: &str) -> Regex {
    // The provider can pad an Ink status line with non-breaking spaces.
    Regex::new(&pattern.replace(r"\s", &format!("[{WHITESPACE_PATTERN}]")))
        .expect("static goal screen pattern")
}

pub fn indicator(screen: &str) -> Indicator {
    strip_ansi(screen)
        .rsplit('\n')
        .take(INDICATOR_ROWS)
        .find_map(|row| GOAL.captures(row))
        .map_or(Indicator::Absent, |goal| Indicator::Active {
            max_age_ms: age(&goal),
        })
}

/// The boxed helper supplies the cursor row of the verified empty composer.
/// Claude renders its goal on the row above the composer's top rule.
pub fn focused_indicator(screen: &str, cursor_row: usize) -> Option<Indicator> {
    focused_indicator_for(screen, cursor_row, "")
}

/// Check the provider's status above the exact composer involved in the write.
pub fn focused_indicator_for(screen: &str, cursor_row: usize, command: &str) -> Option<Indicator> {
    let glyph = "❯";
    let (first, evidence) = composer::focused_prompt(screen, command, glyph, cursor_row)?;
    let required = if command.is_empty() {
        PromptEvidence::Empty
    } else {
        PromptEvidence::Present
    };
    if evidence != required {
        return None;
    }
    let plain = strip_ansi(screen);
    if !(composer::ready_for_wake(screen, glyph)
        || admission::screen_refusal(&plain).is_none() && claude_background_composer(screen))
    {
        return None;
    }
    let status_row = first.checked_sub(2)?;
    let mut rows = plain.split('\n').skip(status_row.saturating_sub(1));
    if status_row > 0 && rows.next().is_some_and(claude_working_line) {
        return None;
    }
    let status = rows.next()?;
    if !admission::horizontal_rule(rows.next()?) {
        return None;
    }
    goal_status(status.trim_matches(js_space))
}

fn goal_status(status: &str) -> Option<Indicator> {
    let Some(marker) = status.find('◎') else {
        return Some(Indicator::Absent);
    };
    if marker != 0 && !compact_warning(status[..marker].trim_end_matches(js_space)) {
        return None;
    }
    let status = &status[marker..];
    let goal = GOAL.captures(status)?;
    let matched = goal.get(0)?;
    let closing = if goal.get(2).is_some() { ")" } else { "" };
    if matched.start() != 0 || status.get(matched.end()..)? != closing {
        return None;
    }
    Some(Indicator::Active {
        max_age_ms: age(&goal),
    })
}

fn compact_warning(prefix: &str) -> bool {
    prefix
        .strip_suffix("% until auto-compact ·")
        .and_then(|count| count.parse::<u8>().ok())
        .is_some_and(|count| count <= 100)
}

fn age(goal: &Captures<'_>) -> Option<f64> {
    let count: f64 = goal.get(1)?.as_str().parse().ok()?;
    let units = match goal.get(2)?.as_str().as_bytes() {
        [b's' | b'S'] => 1000.0,
        [b'm' | b'M'] => MINUTE,
        [b'h' | b'H'] => 60.0 * MINUTE,
        [b'd' | b'D'] => 24.0 * 60.0 * MINUTE,
        _ => return None,
    };
    Some((count + 1.0) * units)
}

pub fn lost_to_sign_in(screen: &str) -> bool {
    let text = strip_ansi(screen);
    let Some(lost) = LOST_TO_SIGN_IN.find_iter(&text).last() else {
        return false;
    };
    SET_ECHO
        .find_iter(&text)
        .last()
        .is_none_or(|set| lost.start() > set.start())
}
