//! Distinguish current model and subscription limits in a Claude frame.
use super::{Reset, pattern};
use crate::{
    plan_limits::{TerminalLimit, Window},
    terminal_composer::{admission, js_space, strip_ansi},
};
use regex_lite::Regex;
use std::sync::LazyLock;

const FAMILIES: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];
const MODEL_NOTICE_ROWS: usize = 12;
const NOTICE_HEAD_UNITS: usize = 24;
static MODEL_NOTICE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r"(?i)\b(?:hit|reached)\s+your\s+({})\s+limit\b",
        FAMILIES.join("|")
    ))
});
static FAMILY_WORD: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r"(?i)\b(?:{})\b", FAMILIES.join("|"))));
static WEEKLY: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\bweek(?:ly)?\b"));
static FIVE_HOUR: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\b(?:5|five)[- ]hour\b|\bsession limit\b"));

pub struct ModelNotice {
    pub family: &'static str,
    pub surface: Option<admission::LimitSurface>,
    pub reset_text: Vec<u16>,
}

pub fn model_family(word: &str) -> Option<&'static str> {
    FAMILIES
        .into_iter()
        .find(|family| family.eq_ignore_ascii_case(word))
}

pub fn model_notice(screen: &str) -> Option<ModelNotice> {
    let surface = admission::limit_surface(screen);
    let plain = strip_ansi(screen);
    let rows: Vec<_> = notice_rows(&plain).collect();
    let start = if surface.is_some() {
        0
    } else {
        rows.len().saturating_sub(MODEL_NOTICE_ROWS)
    };
    let family = named_family(&rows[start..].join("\n"))?;
    Some(ModelNotice {
        family,
        surface,
        reset_text: rows.join("\n").encode_utf16().collect(),
    })
}

/// Whether the provider displays a limit menu, footer or recent model notice.
pub fn limit_visible(screen: &str) -> bool {
    if admission::limit_surface(screen).is_some() {
        return true;
    }
    let plain = strip_ansi(screen);
    let mut rows: Vec<_> = notice_rows(&plain).rev().take(MODEL_NOTICE_ROWS).collect();
    rows.reverse();
    MODEL_NOTICE.is_match(&rows.join("\n"))
}

fn notice_rows(plain: &str) -> impl DoubleEndedIterator<Item = &str> {
    plain
        .split('\n')
        .map(|row| row.trim_end_matches(js_space))
        .filter(|row| !row.is_empty())
}

fn named_family(text: &str) -> Option<&'static str> {
    model_family(MODEL_NOTICE.captures_iter(text).last()?.get(1)?.as_str())
}

/// Classify the matched reset from a recent-row capture. A model named in
/// front of the reset's text excludes that notice from the account policy.
pub fn account_limit(rows: &[u16], found: &Reset<'_>) -> Option<TerminalLimit> {
    let head = &found.matched[..found.matched.len().min(NOTICE_HEAD_UNITS)];
    if head.is_empty() {
        return None;
    }
    let (row, end) = rows
        .rsplit(|&unit| unit == u16::from(b'\n'))
        .find_map(|row| {
            let start = row.windows(head.len()).position(|slice| slice == head)?;
            Some((row, start + head.len()))
        })
        .unwrap_or((found.matched, head.len()));
    if FAMILY_WORD.is_match(&String::from_utf16_lossy(&row[..end])) {
        return None;
    }
    let row = String::from_utf16_lossy(row);
    let window = if WEEKLY.is_match(&row) {
        Some(Window::Weekly)
    } else if FIVE_HOUR.is_match(&row) {
        Some(Window::FiveHour)
    } else {
        None
    };
    Some(TerminalLimit {
        window,
        reset_at: found.at as f64,
    })
}
