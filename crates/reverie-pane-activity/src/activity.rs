//! Working, idle, watching and signed-out readings of one pane (`session-activity.ts`,
//! `session.ts` `_probePaneWorking`, `employee-supervisor-policy.ts` `readSignedOutPane`).
//!
//! A working pane repaints and an idle one emits nothing, so the stream decides first
//! (the streak math below); a capture of the pane then names a running turn by the CLI's
//! own working line, a turn handed to workers by its awaiting line, background work by
//! its watching chip, and a refused sign-in by the footer Claude writes.
use crate::{
    cli_patterns::{CliScreenPatterns, WatchingRule},
    screen_regex::ScreenRegex,
    screen_text::{built, filled_rows, starts_with_space, strip_ansi, take_units, trim, trim_end},
};
use regex::Regex;
use std::sync::LazyLock;

/// A gap longer than this ends a run of continuous output.
pub const ACTIVITY_GAP_MS: u64 = 2_000;
/// Continuous output for this long means the pane is working.
pub const WORKING_STREAK_MS: u64 = 2_000;
/// Silence for this long confirms the pane went idle.
pub const IDLE_SILENCE_MS: u64 = 2_500;
/// How often a pending idle confirmation re-checks a pane that is still noisy.
pub const IDLE_RECHECK_MS: u64 = 500;
/// Floor between two pane probes for one session.
pub const PANE_PROBE_MIN_INTERVAL_MS: u64 = 1_500;
/// When to look again at a pane the probe called working.
pub const PANE_PROBE_RECHECK_MS: u64 = 5_000;
/// Rows at the foot of a capture that may hold the watching chip by default.
pub const WATCHING_TAIL_LINES: usize = 1;
/// Longest label a watching badge carries, in UTF-16 units.
pub const MAX_WATCHING_LABEL_CHARS: usize = 40;
/// How far above the composer the turn's closing row may sit.
pub const AWAITING_SEARCH_ROWS: usize = 6;
/// How often an idle session's screen is re-read for a dialog.
pub const PANE_DIALOG_SCAN_MS: u64 = 30_000;
/// How soon a pane showing a dialog is re-read after input reached it.
pub const PANE_DIALOG_RECHECK_MS: u64 = 1_000;
/// Rows at the foot of an idle pane that may say its agent is signed out.
pub const SIGNED_OUT_ROWS: usize = 8;

/// The working line every session used before the registry carried one, and the one a CLI
/// that declares none still uses.
pub const CLAUDE_WORKING_LINE: &str = r"…\s*\((?:\d+h\s+)?(?:\d+m\s+)?\d+s\b|esc to interrupt";

static CLAUDE_WORKING: LazyLock<ScreenRegex> = LazyLock::new(|| {
    ScreenRegex::shipped(CLAUDE_WORKING_LINE)
        .unwrap_or_else(|refusal| panic!("Claude working line: {refusal}"))
});
static SIGNED_OUT_FOOTER: LazyLock<Regex> = LazyLock::new(|| {
    built(concat!(
        r"Not logged in · Run /login|· Please run /login|",
        r"unrecoverable error \(authentication failed\)|Paste code here if prompted"
    ))
});
static CSI: LazyLock<Regex> = LazyLock::new(|| built(r"\x1b\[[0-9;?]*[A-Za-z]"));

/// An unbroken run of PTY output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActivityStreak {
    pub started_at: u64,
    pub last_at: u64,
}

/// Fold one output chunk into the current streak, starting a new one after a gap.
pub fn track_activity_streak(
    streak: Option<ActivityStreak>,
    now: u64,
    gap_ms: u64,
) -> ActivityStreak {
    match streak {
        Some(streak) if now.saturating_sub(streak.last_at) <= gap_ms => ActivityStreak {
            started_at: streak.started_at,
            last_at: now,
        },
        _ => ActivityStreak {
            started_at: now,
            last_at: now,
        },
    }
}

/// Whether a streak has run long enough, measured on its own span, to mean work.
pub fn is_sustained_activity(streak: Option<ActivityStreak>, streak_ms: u64) -> bool {
    streak.is_some_and(|streak| streak.last_at.saturating_sub(streak.started_at) >= streak_ms)
}

/// Whether the pane has been silent long enough to call it idle.
pub fn is_pane_quiet(last_activity_at: u64, now: u64, silence_ms: u64) -> bool {
    now.saturating_sub(last_activity_at) >= silence_ms
}

/// The next step of a pending idle confirmation after the screen read.
pub enum IdleConfirmation {
    Recheck,
    Working,
    AnnounceIdle,
    AlreadyIdle,
}

/// An absent observation means the screen's registration changed. A confirmed
/// unreadable screen permits the existing quiet-output fallback.
pub fn confirm_idle(
    observed: Option<Option<bool>>,
    last_activity_at: u64,
    now: u64,
    needs_idle_event: bool,
) -> IdleConfirmation {
    match observed {
        None => IdleConfirmation::Recheck,
        _ if !is_pane_quiet(last_activity_at, now, IDLE_SILENCE_MS) => IdleConfirmation::Recheck,
        Some(Some(true)) => IdleConfirmation::Working,
        Some(_) if needs_idle_event => IdleConfirmation::AnnounceIdle,
        Some(_) => IdleConfirmation::AlreadyIdle,
    }
}

/// The background work a pane's chip names (`1 monitor`), searched bottom row first in the
/// CLI's window of non-blank rows; `None` when it shows none.
pub fn watching_label(pane: Option<&str>, rule: &WatchingRule) -> Option<String> {
    let rows = filled_rows(pane.filter(|pane| !pane.is_empty())?);
    let window = rows.len().saturating_sub(rule.rows.max(1));
    rows[window..].iter().rev().find_map(|row| {
        if rule
            .refuse_row
            .as_deref()
            .is_some_and(|refused| row_refused(row, refused))
        {
            return None;
        }
        let label = trim(rule.line.group_or_whole(row)?);
        let label = take_units(label, MAX_WATCHING_LABEL_CHARS);
        (!label.is_empty()).then(|| label.to_owned())
    })
}

/// `^(?!.*X)`: the row up to its first line terminator contains `refused`.
fn row_refused(row: &str, refused: &str) -> bool {
    row.split(['\r', '\u{2028}', '\u{2029}'])
        .next()
        .is_some_and(|line| line.contains(refused))
}

/// Whether the newest turn above the composer ended handing off to workers the CLI waits
/// for. Only the first column-zero row above the last composer row counts.
pub fn is_awaiting_workers(pane: Option<&str>, pattern: &ScreenRegex, glyph: &str) -> bool {
    let Some(pane) = pane.filter(|pane| !pane.is_empty()) else {
        return false;
    };
    let plain = strip_ansi(pane);
    let rows: Vec<&str> = plain.split('\n').map(trim_end).collect();
    let Some(composer) = rows.iter().rposition(|row| {
        row.trim_start_matches(|c| c == '│' || reverie_core::terminal_composer::js_space(c))
            .starts_with(glyph)
    }) else {
        return false;
    };
    let lowest = composer.saturating_sub(AWAITING_SEARCH_ROWS);
    rows[lowest..composer]
        .iter()
        .rev()
        .find(|row| !row.is_empty() && !starts_with_space(row) && !composer_frame(row))
        .is_some_and(|row| pattern.is_match(row))
}

/// A row opening with a box-drawing character (`/^[─-╿]/`) is the composer's frame.
fn composer_frame(row: &str) -> bool {
    row.chars()
        .next()
        .is_some_and(|c| ('\u{2500}'..='\u{257f}').contains(&c))
}

/// The pane probe's verdict on one capture: the CLI's working line (Claude's when it
/// declares none), or a turn that ended waiting for workers.
pub fn pane_working(pane: &str, patterns: &CliScreenPatterns) -> bool {
    working_line(pane, patterns) || awaits_workers(pane, patterns)
}

/// Match the CLI's status line in recent output, without inferring work from an incomplete screen.
pub fn working_line(text: &str, patterns: &CliScreenPatterns) -> bool {
    let working = patterns.working_line.as_ref().unwrap_or(&CLAUDE_WORKING);
    working.is_match(text)
}

/// `_paneAwaitsWorkers`: false for a CLI without an awaiting line.
pub fn awaits_workers(pane: &str, patterns: &CliScreenPatterns) -> bool {
    patterns.awaiting_line.as_ref().is_some_and(|pattern| {
        is_awaiting_workers(
            Some(pane),
            pattern,
            patterns.prompt_glyph.as_deref().unwrap_or("❯"),
        )
    })
}

/// Whether an idle pane says its agent is not signed in: Claude's footer or the error row
/// of the turn that failed, on the last rows only. False when the pane could not be read.
pub fn signed_out_pane(screen: Option<&str>) -> bool {
    let Some(screen) = screen.filter(|screen| !screen.is_empty()) else {
        return false;
    };
    let plain = CSI.replace_all(screen, "");
    let mut rows: Vec<&str> = plain.split('\n').collect();
    while rows.last().is_some_and(|row| trim(row).is_empty()) {
        rows.pop();
    }
    let from = rows.len().saturating_sub(SIGNED_OUT_ROWS);
    rows[from..]
        .iter()
        .any(|row| SIGNED_OUT_FOOTER.is_match(row))
}

#[cfg(test)]
mod tests;
