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
use reverie_core::terminal_composer::{self, MAX_SCREEN_UNITS, PromptEvidence};

mod machine;
#[cfg(test)]
mod tests;

pub use machine::{Effect, Finish, Input, SubmitFlow, UnexpectedInput, WriteGate};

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

/// Whether text goes to a CLI as a bracketed paste rather than keys.
pub fn pastes_instead_of_keys(key_burst_max_chars: Option<usize>, text: &[u16]) -> bool {
    key_burst_max_chars.is_some_and(|limit| text.len() > limit)
        && !text
            .iter()
            .any(|c| matches!(c, 0x0000..=0x001f | 0x007f..=0x009f))
}

/// `promptStillInComposer`: `Some(true)` holding exactly the text, `Some(false)` empty.
fn prompt_still_in_composer(
    screen: &str,
    text: Option<&str>,
    glyph: &str,
    allow_opaque: bool,
) -> Option<bool> {
    if screen.encode_utf16().count() > MAX_SCREEN_UNITS {
        return None;
    }
    match terminal_composer::optional_prompt_evidence(screen, text, glyph, allow_opaque) {
        PromptEvidence::Present => Some(true),
        PromptEvidence::Empty => Some(false),
        PromptEvidence::Unverified => None,
    }
}

/// `composerIsEmpty`.
fn composer_is_empty(screen: Option<&[u16]>, glyph: &str) -> bool {
    screen
        .filter(|units| units.len() <= MAX_SCREEN_UNITS)
        .and_then(|units| String::from_utf16(units).ok())
        .is_some_and(|screen| terminal_composer::body(&screen, glyph).as_deref() == Some(""))
}

/// Did a turn start for `text`? `Some(true)`: the composer that held it reads empty, or for
/// a CLI whose composer is not read, its busy line shows. `Some(false)`: the composer still
/// holds exactly the text, or a declared busy line has not shown. `None`: nothing can say.
/// On a readable composer only the text leaving it counts: a busy line is no evidence.
fn turn_started(
    screen: Option<&[u16]>,
    text: Option<&str>,
    signals: &TurnSignals,
    held_before: bool,
    from_empty_composer: bool,
) -> Option<bool> {
    let raw = screen?;
    let decoded = String::from_utf16(raw).ok();
    let still = decoded.as_deref().and_then(|frame| {
        (!signals.glyph().is_empty())
            .then(|| prompt_still_in_composer(frame, text, signals.glyph(), from_empty_composer))
            .flatten()
    });
    if still == Some(true) {
        return Some(false);
    }
    let left = still == Some(false) && held_before;
    if signals.reads_composer() {
        return left.then_some(true);
    }
    if signals.working_line.as_ref().is_some_and(|working| {
        let screen = decoded.unwrap_or_else(|| String::from_utf16_lossy(raw));
        working.is_match(&strip_ansi(&screen))
    }) {
        return Some(true);
    }
    if left {
        return Some(true);
    }
    signals.working_line.is_some().then_some(false)
}
