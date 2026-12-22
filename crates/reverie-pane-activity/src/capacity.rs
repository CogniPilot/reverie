//! Resume a Codex turn that died because the model was at capacity (`capacity-stall.ts`).
//!
//! Codex ends such a turn with its own `■ Selected model is at capacity.` row and sits at
//! an empty composer. When the pane is idle and the last transcript row above an empty
//! composer is that error, `continue` is typed after a backoff, re-reading the screen before
//! every try. The timers are the caller's: this machine says what to arm and what to send.
use crate::screen_text::{built, strip_ansi, trim_end};
use regex::Regex;
use reverie_core::terminal_composer;
use std::{collections::HashSet, sync::LazyLock};

/// Waits before each retry; the list's length caps the attempts.
pub const CAPACITY_RETRY_DELAYS_MS: [u64; 10] = [
    60_000, 120_000, 300_000, 600_000, 900_000, 900_000, 900_000, 900_000, 900_000, 900_000,
];
/// What is typed to resume the turn.
pub const CAPACITY_RETRY_PROMPT: &str = "continue";
/// After output that mentions capacity, look at the settled screen this much later.
pub const CAPACITY_CHECK_DELAY_MS: u64 = 3_000;
/// The only composer glyph whose capacity row is known.
const CODEX_GLYPH: &str = "›";

static CAPACITY_ERROR_ROW: LazyLock<Regex> = LazyLock::new(|| {
    built(
        r"^■ [^\n\r\u{2028}\u{2029}]*(?i-u:\bat capacity\b|server_is_overloaded|\boverloaded\b|\bhigh demand\b)",
    )
});
static CAPACITY_WORDS: LazyLock<Regex> =
    LazyLock::new(|| built(r"(?i-u:at capacity|server_is_overloaded|overloaded|high demand)"));

/// The capacity error that ended the last turn, or `None` when the screen does not show
/// exactly that above an empty Codex composer.
pub fn capacity_stall_line(screen: Option<&str>, glyph: &str) -> Option<String> {
    let screen = screen.filter(|screen| !screen.is_empty())?;
    if glyph != CODEX_GLYPH || terminal_composer::body(screen, glyph).as_deref() != Some("") {
        return None;
    }
    let plain = strip_ansi(screen);
    let rows: Vec<&str> = plain.split('\n').collect();
    let composer = rows.iter().rposition(|row| row.starts_with(glyph))?;
    let row = rows[..composer]
        .iter()
        .rev()
        .map(|row| trim_end(row))
        .find(|row| !row.is_empty())?;
    CAPACITY_ERROR_ROW.is_match(row).then(|| row.to_owned())
}

/// What the session shows when the machine looks.
#[derive(Clone, Copy, Debug)]
pub struct CapacityView<'a> {
    pub stopped: bool,
    pub working: bool,
    pub screen: Option<&'a str>,
    pub glyph: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CapacityEvent {
    /// Arm the retry timer for `delay_ms`, then call [`CapacityRetry::fire`].
    Scheduled {
        attempt: usize,
        delay_ms: u64,
        line: String,
    },
    /// `continue` went in.
    Retried { attempt: usize },
    /// Out of tries: the session is left for a person.
    GaveUp { attempts: usize, line: String },
}

/// What a retry timer's firing asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fire {
    /// Not now (paused, stopped or working); the next turn end looks again.
    Skip,
    /// The screen no longer shows the stall: the streak is forgotten.
    Forget,
    /// Type [`CAPACITY_RETRY_PROMPT`] into an empty composer and report with `sent`.
    Send { attempt: usize },
}

/// One per session.
#[derive(Clone, Debug)]
pub struct CapacityRetry {
    delays: Vec<u64>,
    attempts: usize,
    gave_up: bool,
    holds: HashSet<u64>,
    next_hold: u64,
    retry_armed: bool,
    check_armed: bool,
}

impl Default for CapacityRetry {
    fn default() -> Self {
        Self::new(CAPACITY_RETRY_DELAYS_MS.to_vec())
    }
}

impl CapacityRetry {
    pub fn new(delays: Vec<u64>) -> Self {
        Self {
            delays,
            attempts: 0,
            gave_up: false,
            holds: HashSet::new(),
            next_hold: 0,
            retry_armed: false,
            check_armed: false,
        }
    }

    /// Something else (a plan move) owns the composer.
    pub fn paused(&self) -> bool {
        !self.holds.is_empty()
    }

    /// Hold retries; release with the returned id.
    pub fn pause(&mut self) -> u64 {
        self.next_hold += 1;
        self.holds.insert(self.next_hold);
        self.next_hold
    }

    /// Idempotent. True when the last hold went: the caller looks at the screen again.
    pub fn release(&mut self, hold: u64) -> bool {
        self.holds.remove(&hold) && self.holds.is_empty()
    }

    /// Streamed output: true when the caller should arm a check in
    /// [`CAPACITY_CHECK_DELAY_MS`] and then call [`Self::check_due`].
    pub fn note_output(&mut self, clean: &str) -> bool {
        if self.check_armed || self.retry_armed || !CAPACITY_WORDS.is_match(clean) {
            return false;
        }
        self.check_armed = true;
        true
    }

    /// Whether a screen read can inform a retry decision now.
    pub fn can_observe(&self, stopped: bool, working: bool, firing: bool) -> bool {
        !self.paused() && !stopped && !working && (firing || !self.retry_armed)
    }

    /// The check timer fired.
    pub fn check_due(&mut self, view: &CapacityView<'_>) -> Option<CapacityEvent> {
        self.check_armed = false;
        self.check(view)
    }

    /// Read the screen at a turn end: schedule the next retry, give up, or forget the streak.
    pub fn check(&mut self, view: &CapacityView<'_>) -> Option<CapacityEvent> {
        if !self.can_observe(view.stopped, view.working, false) {
            return None;
        }
        let Some(line) = capacity_stall_line(view.screen, view.glyph) else {
            self.attempts = 0;
            self.gave_up = false;
            return None;
        };
        let Some(&delay_ms) = self.delays.get(self.attempts) else {
            if self.gave_up {
                return None;
            }
            self.gave_up = true;
            return Some(CapacityEvent::GaveUp {
                attempts: self.attempts,
                line,
            });
        };
        self.retry_armed = true;
        Some(CapacityEvent::Scheduled {
            attempt: self.attempts + 1,
            delay_ms,
            line,
        })
    }

    /// The retry timer fired.
    pub fn fire(&mut self, view: &CapacityView<'_>) -> Fire {
        self.retry_armed = false;
        if !self.can_observe(view.stopped, view.working, true) {
            return Fire::Skip;
        }
        if capacity_stall_line(view.screen, view.glyph).is_none() {
            self.attempts = 0;
            return Fire::Forget;
        }
        self.attempts += 1;
        Fire::Send {
            attempt: self.attempts,
        }
    }

    /// How the send ended. Not written means the composer was not empty after all.
    pub fn sent(&self, attempt: usize, written: bool) -> Option<CapacityEvent> {
        written.then_some(CapacityEvent::Retried { attempt })
    }

    /// The session is going away: forget both timers.
    pub fn destroy(&mut self) {
        self.retry_armed = false;
        self.check_armed = false;
    }

    /// How many tries the delay list allows.
    pub fn limit(&self) -> usize {
        self.delays.len()
    }
}

#[cfg(test)]
mod tests;
