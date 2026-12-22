//! Type a line into an agent CLI's composer and submit it (`submit-settle.ts`, with the
//! stuck-composer rules of 012b37357), as a state machine with no IO.
//!
//! The caller performs each [`Effect`] and resumes the flow with what it observed. Reads
//! that decide whether a key is sent are `Capture` (the caller reads synchronously, right
//! before the next key); reads that only watch the pane are `Watch`. A write that owns the
//! composer (an idle-only wake, a capacity retry) needs a provably empty composer, sees
//! exactly its own text there before Enter, and when Enter cannot be justified leaves the
//! text typed and unsent, which the caller records ([`crate::office_text`]).
use crate::{screen_regex::ScreenRegex, screen_text::strip_ansi};
use reverie_core::terminal_composer::{self, PromptEvidence};

mod machine;
#[cfg(test)]
mod tests;

pub use machine::{Effect, Finish, Input, SubmitFlow, UnexpectedInput, WriteGate};

/// Text up to this long keeps the fixed gap before Enter.
pub const SHORT_TEXT_CHARS: usize = 120;
/// The fixed gap between text and Enter.
pub const SHORT_SETTLE_MS: u64 = 50;
/// A long burst waits at least this long, past the CLI's paste-burst window.
pub const SETTLE_MIN_MS: u64 = 150;
/// Never wait longer than this for a paste to settle.
pub const SETTLE_MAX_MS: u64 = 2_000;
/// How often the pane is read while a long paste settles.
pub const SETTLE_POLL_MS: u64 = 50;
/// After Enter, the pane is read this often, up to the window.
pub const CONFIRM_POLL_MS: u64 = 100;
pub const CONFIRM_WINDOW_MS: u64 = 1_000;
/// How long a write that owns the composer waits for its text to show before Enter.
pub const TEXT_SHOW_WINDOW_MS: u64 = 1_000;
/// Codex's composer glyph: every write into it must own the composer.
pub const CODEX_GLYPH: &str = "›";

/// How a submit ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubmitOutcome {
    Started,
    StartedAfterRetry,
    NotStarted,
    Unverified,
    NotWritten,
}

impl SubmitOutcome {
    pub fn code(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::StartedAfterRetry => "started-after-retry",
            Self::NotStarted => "not-started",
            Self::Unverified => "unverified",
            Self::NotWritten => "not-written",
        }
    }
}

/// What the CLI's registry entry says a turn looks like.
#[derive(Clone, Debug, Default)]
pub struct TurnSignals {
    /// The composer glyph; `None` when the CLI declares none.
    pub glyph: Option<String>,
    /// The busy line; `None` when the CLI declares none.
    pub working_line: Option<ScreenRegex>,
}

impl TurnSignals {
    fn glyph(&self) -> &str {
        self.glyph.as_deref().unwrap_or_default()
    }

    /// The composer reader is verified on this CLI, so the composer says whether text left.
    pub fn reads_composer(&self) -> bool {
        self.glyph
            .as_deref()
            .is_some_and(|glyph| !glyph.is_empty() && terminal_composer::glyph_verified(glyph))
    }
}

/// The longest wait before Enter for text of `length` UTF-16 units.
pub fn settle_budget_ms(length: usize, floor_ms: u64) -> u64 {
    if length <= SHORT_TEXT_CHARS {
        return floor_ms;
    }
    let scaled = SETTLE_MIN_MS + u64::try_from(length).unwrap_or(u64::MAX).div_ceil(2);
    floor_ms.max(scaled.min(SETTLE_MAX_MS))
}

/// Whether text goes to a CLI as a bracketed paste rather than keys.
pub fn pastes_instead_of_keys(key_burst_max_chars: Option<usize>, text: &str) -> bool {
    key_burst_max_chars.is_some_and(|limit| text.encode_utf16().count() > limit)
        && !text
            .chars()
            .any(|c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
}

/// `promptStillInComposer`: `Some(true)` holding exactly the text, `Some(false)` empty.
pub fn prompt_still_in_composer(
    screen: &str,
    text: &str,
    glyph: &str,
    allow_opaque: bool,
) -> Option<bool> {
    match terminal_composer::prompt_evidence(screen, text, glyph, allow_opaque) {
        PromptEvidence::Present => Some(true),
        PromptEvidence::Empty => Some(false),
        PromptEvidence::Unverified => None,
    }
}

/// `composerIsEmpty`.
pub fn composer_is_empty(screen: Option<&str>, glyph: &str) -> bool {
    screen.is_some_and(|screen| terminal_composer::body(screen, glyph).as_deref() == Some(""))
}

/// Did a turn start for `text`? `Some(true)`: the composer that held it reads empty, or for
/// a CLI whose composer is not read, its busy line shows. `Some(false)`: the composer still
/// holds exactly the text, or a declared busy line has not shown. `None`: nothing can say.
/// On a readable composer only the text leaving it counts: a busy line is no evidence.
pub fn turn_started(
    screen: Option<&str>,
    text: &str,
    signals: &TurnSignals,
    held_before: bool,
    from_empty_composer: bool,
) -> Option<bool> {
    let screen = screen?;
    let still = signals
        .glyph
        .as_deref()
        .filter(|glyph| !glyph.is_empty())
        .and_then(|glyph| prompt_still_in_composer(screen, text, glyph, from_empty_composer));
    if still == Some(true) {
        return Some(false);
    }
    let left = still == Some(false) && held_before;
    if signals.reads_composer() {
        return left.then_some(true);
    }
    if signals
        .working_line
        .as_ref()
        .is_some_and(|working| working.is_match(&strip_ansi(screen)))
    {
        return Some(true);
    }
    if left {
        return Some(true);
    }
    signals.working_line.is_some().then_some(false)
}
