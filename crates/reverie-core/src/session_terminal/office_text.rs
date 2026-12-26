//! What the Office itself typed into one composer and cannot say was sent
//! (the `session.ts` sweep, fixes 012b37357 and be3710c08).
//!
//! Claude Code 2.1.346 panes piled 20 to 50 rows of the Office's own unsent lines when a
//! line whose Enter was withheld read as an empty composer and the next was typed after it.
//! This ledger holds the next automated line while a typed one has not shown, recognises a
//! composer that holds nothing but the Office's own lines in the order typed (a person's
//! text matches nothing, so it is never sent or cleared), and paces the sweep that presses
//! Enter for such a pile on an idle pane without waiting for the next write.
use crate::{
    chat_message::whitespace,
    terminal_composer::{self, MAX_PROMPT_UNITS, PromptEvidence, js_space},
};

mod session;
pub(super) use session::OfficeComposerState;
pub use session::{OfficeComposerLook, OfficeComposerRefusal};

/// An unseen line holds the next automated line at most this long.
pub const UNSEEN_HOLD_MS: u64 = 30 * 60_000;
/// Lines are remembered this long for matching a pile that shows late.
pub const RETAIN_MS: u64 = 6 * 60 * 60_000;
/// At most this many lines are remembered; the oldest go first.
pub const MAX_LINES: usize = 16;
/// First look for unsent lines in an idle composer.
pub const OFFICE_SWEEP_MS: u64 = 15_000;
/// The longest wait between two looks.
pub const OFFICE_SWEEP_MAX_MS: u64 = 10 * 60_000;

#[derive(Clone, Debug)]
struct Line {
    text: Vec<u16>,
    at: u64,
    /// A later read found the composer holding text.
    seen: bool,
    /// Never shown while the CLI was seen taking input: matched, no longer holding.
    lost: bool,
}

/// One composer's record of the Office's unsent lines.
#[derive(Clone, Debug, Default)]
pub struct OfficeComposerText {
    lines: Vec<Line>,
}

impl OfficeComposerText {
    /// The Office typed `text` and cannot say it was sent; `seen` when the composer was read
    /// holding it.
    pub fn typed(&mut self, text: &str, seen: bool, now: u64) {
        self.typed_units(text.encode_utf16().collect(), seen, now);
    }

    /// Paired terminal input can contain individual UTF-16 code units. Keep
    /// them exact so a visible replacement character never proves ownership.
    pub fn typed_units(&mut self, text: Vec<u16>, seen: bool, now: u64) {
        if text.is_empty() {
            return;
        }
        self.lines.push(Line {
            text,
            at: now,
            seen,
            lost: false,
        });
        let excess = self.lines.len().saturating_sub(MAX_LINES);
        self.lines.drain(..excess);
    }

    fn retain(&mut self, now: u64) {
        self.lines
            .retain(|line| now.saturating_sub(line.at) < RETAIN_MS);
    }

    /// A read of the composer: `Some("")` empty, `Some(text)` holding text, `None` unread.
    /// Seen lines leave with an empty composer; an empty composer under a running turn means
    /// the CLI takes input, so lines never shown were lost.
    pub fn observe(&mut self, body: Option<&str>, turn_running: bool, now: u64) {
        self.observe_body(body.map(str::is_empty), turn_running, now);
    }

    /// Apply the empty/occupied observation without copying the screen text.
    pub fn observe_body(&mut self, empty: Option<bool>, turn_running: bool, now: u64) {
        self.retain(now);
        match empty {
            None => {}
            Some(true) => {
                self.lines.retain(|line| !line.seen);
                if turn_running {
                    self.lines.iter_mut().for_each(|line| line.lost = true);
                }
            }
            Some(false) => self.lines.iter_mut().for_each(|line| line.seen = true),
        }
    }

    /// A typed line has not shown yet and may still: the next automated line waits.
    pub fn holding(&self, now: u64) -> bool {
        self.lines
            .iter()
            .any(|line| !line.seen && !line.lost && now.saturating_sub(line.at) < UNSEEN_HOLD_MS)
    }

    /// How many lines are recorded, after dropping those past retention.
    pub fn count(&mut self, now: u64) -> usize {
        self.retain(now);
        self.lines.len()
    }

    /// The newest recorded line.
    pub fn latest(&self) -> Option<&[u16]> {
        self.lines.last().map(|line| line.text.as_slice())
    }

    /// The text was submitted.
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// The Office's own lines, in the order typed, each at most once, whose concatenation is
    /// the whole composer `body`, ignoring white space; `None` when it holds anything else.
    pub fn matched(&self, body: Option<&str>) -> Option<String> {
        let body: Vec<_> = body?.encode_utf16().collect();
        String::from_utf16(&self.matched_units(&body)?).ok()
    }

    pub fn matched_units(&self, body: &[u16]) -> Option<Vec<u16>> {
        if body.is_empty() || self.lines.is_empty() {
            return None;
        }
        let target = squeeze(body);
        let parts: Vec<_> = self
            .lines
            .iter()
            .map(|line| (line.text.as_slice(), squeeze(&line.text)))
            .collect();
        find_pile(&parts, &target, 0, 0).map(|pile| pile.concat())
    }
}

fn squeeze(text: &[u16]) -> Vec<u16> {
    text.iter()
        .copied()
        .filter(|&unit| !char::from_u32(u32::from(unit)).is_some_and(js_space))
        .collect()
}

/// Depth-first, as the TypeScript `found`: the earliest lines that tile the target.
fn find_pile<'p>(
    parts: &[(&'p [u16], Vec<u16>)],
    target: &[u16],
    from: usize,
    at: usize,
) -> Option<Vec<&'p [u16]>> {
    if at == target.len() {
        return Some(Vec::new());
    }
    parts
        .iter()
        .enumerate()
        .skip(from)
        .find_map(|(index, (text, key))| {
            if key.is_empty() || !target[at..].starts_with(key) {
                return None;
            }
            let mut rest = find_pile(parts, target, index + 1, at + key.len())?;
            rest.insert(0, text);
            Some(rest)
        })
}

/// The sweep's pacing: armed while lines are recorded, doubling after each attempt that
/// did not end the record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OfficeSweep {
    delay_ms: u64,
    issued: u32,
    phase: SweepPhase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SweepPhase {
    Idle,
    Waiting(u32),
    Looking(u32),
}

/// A single scheduled observation for the current composer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SweepTicket {
    pub id: u32,
    pub delay_ms: u64,
}

impl Default for OfficeSweep {
    fn default() -> Self {
        Self {
            delay_ms: OFFICE_SWEEP_MS,
            issued: 0,
            phase: SweepPhase::Idle,
        }
    }
}

impl OfficeSweep {
    pub fn arm(&mut self, recorded: usize, stopped: bool) -> Option<SweepTicket> {
        if self.phase != SweepPhase::Idle {
            return None;
        }
        let delay_ms = self.next_delay(recorded, stopped)?;
        let id = self.issued.checked_add(1)?;
        self.issued = id;
        self.phase = SweepPhase::Waiting(id);
        Some(SweepTicket { id, delay_ms })
    }

    pub fn begin(&mut self, id: u32) -> bool {
        if self.phase != SweepPhase::Waiting(id) {
            return false;
        }
        self.phase = SweepPhase::Looking(id);
        true
    }

    pub fn finish(&mut self, id: u32, attempted: bool) -> bool {
        if self.phase != SweepPhase::Looking(id) {
            return false;
        }
        self.phase = SweepPhase::Idle;
        if attempted {
            self.attempted();
        }
        true
    }

    pub fn cancel(&mut self) {
        self.phase = SweepPhase::Idle;
    }

    /// A line was newly recorded: look again soon.
    pub fn noted(&mut self) {
        self.delay_ms = OFFICE_SWEEP_MS;
    }

    /// The wait before the next look, or `None` when nothing is recorded or the session
    /// stopped.
    pub fn next_delay(&self, recorded: usize, stopped: bool) -> Option<u64> {
        (recorded > 0 && !stopped).then_some(self.delay_ms)
    }

    /// A look pressed Enter for the pile (`resubmitStranded` took it up).
    pub fn attempted(&mut self) {
        self.delay_ms = (self.delay_ms * 2).min(OFFICE_SWEEP_MAX_MS);
    }
}

/// Why a stranded line is not taken up now. Nothing is typed or cleared in any case.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StrandedRefusal {
    NotAdmitted,
    EmptyText,
    UnverifiedComposer,
    InputHeld,
    CapacityTextPending,
    CheckArmed,
    NotIdle,
    Unreadable,
    NotOwnText,
}

/// The session's state when a stranded line is considered.
#[derive(Clone, Copy, Debug)]
pub struct StrandedGate<'a> {
    pub admitted: bool,
    pub input_held: bool,
    pub capacity_text_pending: bool,
    pub check_armed: bool,
    pub idle: bool,
    /// The styled capture, read last.
    pub screen: Option<&'a str>,
    pub glyph: &'a str,
}

/// `resubmitStranded`: the exact composer text to arm the submit check for, when the whole
/// composer is `text` or a pile of the Office's own lines.
pub fn stranded_target(
    text: &str,
    gate: &StrandedGate<'_>,
    ledger: &OfficeComposerText,
) -> Result<String, StrandedRefusal> {
    let refusal = [
        (!gate.admitted, StrandedRefusal::NotAdmitted),
        (
            text.trim_matches(js_space).is_empty(),
            StrandedRefusal::EmptyText,
        ),
        (
            !terminal_composer::glyph_verified(gate.glyph),
            StrandedRefusal::UnverifiedComposer,
        ),
        (gate.input_held, StrandedRefusal::InputHeld),
        (
            gate.capacity_text_pending,
            StrandedRefusal::CapacityTextPending,
        ),
        (gate.check_armed, StrandedRefusal::CheckArmed),
        (!gate.idle, StrandedRefusal::NotIdle),
    ]
    .into_iter()
    .find_map(|(refused, why)| refused.then_some(why));
    if let Some(refusal) = refusal {
        return Err(refusal);
    }
    let screen = gate.screen.ok_or(StrandedRefusal::Unreadable)?;
    stranded_composer_target(Some(text), screen, gate.glyph, ledger)
}

/// The paired caller supplies a fresh screen after passing its input and idle gates.
pub fn stranded_composer_target(
    preferred: Option<&str>,
    screen: &str,
    glyph: &str,
    ledger: &OfficeComposerText,
) -> Result<String, StrandedRefusal> {
    let composer = terminal_composer::body(screen, glyph).ok_or(StrandedRefusal::Unreadable)?;
    let present = |candidate: &str| {
        candidate.encode_utf16().take(MAX_PROMPT_UNITS + 1).count() <= MAX_PROMPT_UNITS
            && matches!(
                terminal_composer::prompt_evidence(screen, candidate, glyph, false),
                PromptEvidence::Present
            )
    };
    if let Some(text) = preferred.filter(|text| present(text)) {
        return Ok(text.to_owned());
    }
    ledger
        .matched(Some(&composer))
        .filter(|pile| present(pile))
        .ok_or(StrandedRefusal::NotOwnText)
}

/// What an idle-only write's outcome does to the record (`_officeOutcome`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OfficeOutcome {
    /// Submitted: the record is cleared.
    Cleared,
    /// A new unsent line was recorded; the sweep restarts from its first delay.
    Recorded,
    /// A pile already recorded line by line; the sweep is only re-armed.
    AlreadyRecorded,
}

/// Apply one idle-only write's outcome: `text` with line breaks removed and trimmed.
pub fn office_outcome(
    ledger: &mut OfficeComposerText,
    sweep: &mut OfficeSweep,
    data: &str,
    submitted: bool,
    now: u64,
) -> OfficeOutcome {
    office_outcome_units(
        ledger,
        sweep,
        &data.encode_utf16().collect::<Vec<_>>(),
        submitted,
        now,
    )
}

/// Normalize terminal input without changing individual UTF-16 units.
pub fn office_line(data: &[u16]) -> Vec<u16> {
    let mut text: Vec<_> = data
        .iter()
        .copied()
        .filter(|unit| !matches!(unit, 10 | 13))
        .collect();
    let end = text
        .iter()
        .rposition(|&unit| !whitespace(unit))
        .map_or(0, |index| index + 1);
    text.truncate(end);
    text
}

pub fn office_outcome_units(
    ledger: &mut OfficeComposerText,
    sweep: &mut OfficeSweep,
    data: &[u16],
    submitted: bool,
    now: u64,
) -> OfficeOutcome {
    if submitted {
        ledger.clear();
        return OfficeOutcome::Cleared;
    }
    let text = office_line(data);
    if ledger.matched_units(&text).is_some() {
        return OfficeOutcome::AlreadyRecorded;
    }
    ledger.typed_units(text, true, now);
    sweep.noted();
    OfficeOutcome::Recorded
}

#[cfg(test)]
mod tests;
