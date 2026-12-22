//! Claude's framed empty composer when a background task replaces its usual key hint.
use super::{CLAUDE, CLAUDE_BUSY, body, js_space, pattern, strip_ansi};
use regex_lite::Regex;
use std::sync::LazyLock;

const MAX_FRAME_UNITS: usize = 131_072;
static FOOTER: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"^⏵⏵ bypass permissions on · [1-9][0-9]{0,2} shells?",
        r"(?: · [1-9][0-9]{0,2} feedback drafts?)?(?: · ↓ to manage)?$",
    ))
});
static TOP: LazyLock<Regex> = LazyLock::new(|| pattern(r"^─{8,}(?: [^\r\n]{1,80} ─+)?$"));
static STATUS_REFUSAL: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)[❯›⏵]|trust|sign[ -]?in|log[ -]?in|permission|approve|allow|esc to interrupt")
});

/// Check the provider chrome and the composer. Callers separately check the live
/// process and whether the provider is running a turn or showing a dialog.
pub fn claude_background_composer(screen: &str) -> bool {
    if screen.encode_utf16().take(MAX_FRAME_UNITS + 1).count() > MAX_FRAME_UNITS
        || body(screen, CLAUDE).as_deref() != Some("")
    {
        return false;
    }
    let plain = strip_ansi(screen);
    let text = plain.trim_end_matches(['\r', '\n']);
    let mut tail = text
        .lines()
        .rev()
        .skip_while(|line| line.trim_matches(js_space).is_empty())
        .take(6);
    if !tail
        .next()
        .is_some_and(|row| FOOTER.is_match(row.trim_matches(js_space)))
    {
        return false;
    }
    let Some(bottom) = tail.next() else {
        return false;
    };
    if !(plain_rule(bottom) || valid_custom_status(bottom) && tail.next().is_some_and(plain_rule)) {
        return false;
    }
    let Some(composer) = tail.next() else {
        return false;
    };
    composer
        .strip_prefix(CLAUDE)
        .is_some_and(|rest| rest.chars().all(|ch| matches!(ch, ' ' | '\t' | '\u{a0}')))
        && tail
            .next()
            .is_some_and(|row| TOP.is_match(row.trim_matches(js_space)))
        && !tail.next().is_some_and(claude_working_line)
}

fn plain_rule(row: &str) -> bool {
    let mut chars = row.trim_matches(js_space).chars();
    chars.by_ref().take(8).filter(|&ch| ch == '─').count() == 8 && chars.all(|ch| ch == '─')
}

fn valid_custom_status(row: &str) -> bool {
    !row.trim_matches(js_space).is_empty()
        && row.encode_utf16().take(513).count() <= 512
        && !STATUS_REFUSAL.is_match(row)
}

pub(crate) fn claude_working_line(row: &str) -> bool {
    let lower = row.to_lowercase();
    CLAUDE_BUSY.is_match(&lower) || lower.contains("esc to interrupt")
}
