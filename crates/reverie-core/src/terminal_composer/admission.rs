//! Read terminal cues shared by automatic goals, model changes and chat wakes.
use super::{MAX_SCREEN_UNITS, body, js_space, pattern, strip_ansi, turn_running};
use crate::chat_message::WHITESPACE_PATTERN;
use regex_lite::Regex;
use std::sync::LazyLock;

const LIMIT_ROWS: usize = 24;
const DIALOG_ROWS: usize = 8;
const DIALOG_RULE_SLACK: usize = 6;
const FOOTER_UNITS: usize = 160;

static LIMIT_MENU: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?si)what do you want to do\?.*\bstop and wait for limit to reset\b")
});
static LIMIT_FOOTER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\bcontinuing automatically at\b[^\n]*\besc to cancel\b"));
static WORKING: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\besc to interrupt\b"));
static RULE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[─━═]{8,}"));
static DIALOG_HINT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        &r"(?i)\b(?:enter|return|⏎)\s+(?:to\s+)?(?:continue|confirm|select|proceed|submit|accept)\b|\besc(?:ape)?\s+to\s+(?:cancel|exit|go\s+back|close|dismiss|skip)\b"
            .replace(r"\s", &format!("[{WHITESPACE_PATTERN}]")),
    )
});

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LimitSurface {
    Menu,
    Footer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Unreadable,
    LimitPrompt,
    Dialog,
    Working,
    NoComposer,
    ComposerNotEmpty,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::LimitPrompt => "limit-prompt",
            Self::Dialog => "dialog",
            Self::Working => "working",
            Self::NoComposer => "no-composer",
            Self::ComposerNotEmpty => "composer-not-empty",
        }
    }
}

fn bounded(screen: &str) -> bool {
    screen.encode_utf16().take(MAX_SCREEN_UNITS + 1).count() <= MAX_SCREEN_UNITS
}

fn bottom_rows(plain: &str) -> impl Iterator<Item = &str> {
    plain
        .rsplit('\n')
        .filter(|line| !line.trim_matches(js_space).is_empty())
}

pub(crate) fn horizontal_rule(line: &str) -> bool {
    RULE.is_match(line)
}

fn surface(plain: &str) -> Option<LimitSurface> {
    let mut rows: Vec<_> = bottom_rows(plain)
        .take(LIMIT_ROWS)
        .map(|line| line.trim_end_matches(js_space))
        .collect();
    rows.reverse();
    let bottom = rows.join("\n");
    if LIMIT_MENU.is_match(&bottom) {
        return Some(LimitSurface::Menu);
    }
    LIMIT_FOOTER
        .is_match(&bottom)
        .then_some(LimitSurface::Footer)
}

pub fn limit_surface(screen: &str) -> Option<LimitSurface> {
    bounded(screen)
        .then(|| surface(&strip_ansi(screen)))
        .flatten()
}

fn dialog(plain: &str, rows: usize) -> Option<&str> {
    let window: Vec<_> = bottom_rows(plain)
        .take(rows.saturating_add(DIALOG_RULE_SLACK))
        .map(|line| line.trim_matches(js_space))
        .collect();
    let end = window
        .iter()
        .enumerate()
        .filter(|(_, line)| horizontal_rule(line))
        .nth(1)
        .map_or(rows.max(1), |(second_rule, _)| second_rule);
    window
        .into_iter()
        .take(end)
        .find(|line| DIALOG_HINT.is_match(line))
}

pub fn dialog_footer(screen: &str, rows: Option<u32>) -> Option<Vec<u16>> {
    if !bounded(screen) {
        return None;
    }
    let plain = strip_ansi(screen);
    let hint = dialog(&plain, rows.map_or(DIALOG_ROWS, |rows| rows as usize))?;
    let words = hint
        .split(js_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    Some(words.join(" ").encode_utf16().take(FOOTER_UNITS).collect())
}

/// The interrupt hint a provider shows in its bottom rows while a turn runs.
pub(crate) fn interrupt_hint(plain: &str) -> bool {
    bottom_rows(plain).take(4).any(|row| WORKING.is_match(row))
}

pub(crate) fn screen_refusal(plain: &str) -> Option<Refusal> {
    if surface(plain).is_some() {
        return Some(Refusal::LimitPrompt);
    }
    if dialog(plain, DIALOG_ROWS).is_some() {
        return Some(Refusal::Dialog);
    }
    interrupt_hint(plain).then_some(Refusal::Working)
}

pub fn idle_refusal(screen: Option<&str>, glyph: &str) -> Option<Refusal> {
    let Some(screen) = screen.filter(|screen| bounded(screen)) else {
        return Some(Refusal::Unreadable);
    };
    if let Some(refusal) = screen_refusal(&strip_ansi(screen)) {
        return Some(refusal);
    }
    // Claude Code 2.1.346 shows no interrupt hint in its bottom rows during a
    // turn; its spinner above the composer is what says a turn runs.
    if turn_running(screen, glyph) {
        return Some(Refusal::Working);
    }
    match body(screen, glyph).as_deref() {
        None => Some(Refusal::NoComposer),
        Some("") => None,
        Some(_) => Some(Refusal::ComposerNotEmpty),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: &str = "──────────\n❯ \n──────────\n⏵⏵ shift+tab to cycle";

    #[test]
    fn admits_an_empty_composer_below_quoted_dialog_text() {
        let screen = format!("● Say ‘Enter to continue’ if the dialog appears.\n{IDLE}");
        assert_eq!(idle_refusal(Some(&screen), "❯"), None);
        let draft = screen.replace("❯ ", "❯ do not submit");
        assert_eq!(
            idle_refusal(Some(&draft), "❯"),
            Some(Refusal::ComposerNotEmpty)
        );
    }

    #[test]
    fn refuses_limit_chrome_and_running_turns_even_with_idle_footer() {
        let menu = format!("What do you want to do?\nStop and wait for limit to reset\n{IDLE}");
        let working = format!("{IDLE}\n✻ Working… (3s · ESC to interrupt)");
        assert_eq!(idle_refusal(Some(&menu), "❯"), Some(Refusal::LimitPrompt));
        assert_eq!(idle_refusal(Some(&working), "❯"), Some(Refusal::Working));
        assert!(!super::super::ready_for_wake(&menu, "❯"));
        assert!(!super::super::ready_for_wake(&working, "❯"));
    }

    #[test]
    fn dialog_footer_normalizes_spacing_and_clips_to_the_original_utf16_budget() {
        let row = format!(
            "\x1b[2mEsc\u{a0}to\u{feff}cancel\t{}💾\x1b[0m",
            "x".repeat(145)
        );
        let footer = dialog_footer(&row, None).unwrap();
        assert_eq!(footer.len(), FOOTER_UNITS);
        assert_eq!(footer.last(), Some(&0xd83d));
        assert!(String::from_utf16_lossy(&footer).starts_with("Esc to cancel x"));
    }
}
