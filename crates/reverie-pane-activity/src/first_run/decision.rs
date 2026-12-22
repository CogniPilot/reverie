//! Rules for automated input at a decision screen (the cross-account follow-ups of
//! 2026-12-19: the Office runs without the owner and escalates to agents).
//!
//! On Claude's "This session belongs to another account" screen, Escape and a plain Enter on
//! the default option both mean Exit, which ends the agent; on its copy confirmation they
//! mean Go Back. An escalated agent or any other automated writer must therefore never send
//! Escape there, and may press Enter only while the selection sits on the owner's accepted
//! option. A held decision screen that nobody answers falls back to a fresh conversation
//! after [`DECISION_FRESH_AFTER_MS`].
use super::{
    CrossAccountPolicy, ProviderScreen, ReportReason, ScreenAnswer, ScreenKey, ScreenReadOptions,
    choose_next_key, cross_account_copy, name_provider_screen, read::selected_option,
    read_provider_screen,
};

/// How long a verified decision may hold an employee before fresh recovery is eligible.
pub const DECISION_FRESH_AFTER_MS: u64 = 15 * 60_000;

/// Supervisor observations normally occur within a minute. A longer interruption
/// must not make a later read look like continuous evidence.
const MAX_DECISION_SAMPLE_GAP_MS: u64 = 2 * 60_000;

pub struct CrossAccountHold<Scope = String, Choice = CrossAccountCopyStep> {
    observation: Option<HeldDecision<Scope, Choice>>,
    last_sample: Option<u64>,
}

struct HeldDecision<Scope, Choice> {
    scope: Scope,
    step: Choice,
    since: u64,
    last: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub struct DecisionAge {
    pub held_ms: u64,
    pub expired: bool,
}

impl<Scope, Choice> Default for CrossAccountHold<Scope, Choice> {
    fn default() -> Self {
        Self {
            observation: None,
            last_sample: None,
        }
    }
}

impl<Scope: Eq, Choice: Eq> CrossAccountHold<Scope, Choice> {
    /// Observe the live widget on the same original provider launch. Missing,
    /// stale or unproven data ends the observed hold.
    pub fn observe(
        &mut self,
        scope: Option<Scope>,
        now: u64,
        step: Option<Choice>,
    ) -> Option<DecisionAge> {
        if self.last_sample.is_some_and(|last| now < last) {
            return None;
        }
        self.last_sample = Some(now);
        let (Some(scope), Some(step)) = (scope, step) else {
            self.observation = None;
            return None;
        };
        let since = self
            .observation
            .as_ref()
            .filter(|prior| prior.continuous(&scope, now, &step))
            .map_or(now, |prior| prior.since);
        self.observation = Some(HeldDecision {
            scope,
            step,
            since,
            last: now,
        });
        Some(DecisionAge {
            held_ms: now - since,
            expired: decision_hold_expired(since, now),
        })
    }

    pub fn clear(&mut self) {
        self.observation = None;
        self.last_sample = None;
    }
}

impl<Scope: Eq, Choice: Eq> HeldDecision<Scope, Choice> {
    fn continuous(&self, scope: &Scope, now: u64, step: &Choice) -> bool {
        &self.scope == scope
            && &self.step == step
            && (self.last..=self.last.saturating_add(MAX_DECISION_SAMPLE_GAP_MS)).contains(&now)
    }
}

/// The visible location of a single authorized step toward Copy or Continue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrossAccountCopyStep {
    pub screen: &'static ProviderScreen,
    pub selection: &'static str,
    pub key: ScreenKey,
}

pub fn cross_account_copy_step(
    text: &str,
    options: &ScreenReadOptions<'_>,
) -> Option<CrossAccountCopyStep> {
    let reading = read_provider_screen(
        text,
        &ScreenReadOptions {
            cross_account: CrossAccountPolicy::Copy,
            ..*options
        },
    )?;
    let answer = cross_account_copy(reading.screen.id)?;
    Some(CrossAccountCopyStep {
        screen: reading.screen,
        selection: selected_option(text, &answer)?,
        key: reading.key?,
    })
}

/// Why automated input is refused at a decision screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionRefusal {
    /// Escape means Exit (or Go Back) here.
    Escape,
    /// Enter would confirm an option other than the accepted one.
    EnterOffAccepted,
    /// Anything else typed at a menu moves or confirms nothing the Office can vouch for.
    OtherInput,
}

impl DecisionRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Escape => "decision-screen-escape",
            Self::EnterOffAccepted => "decision-screen-enter",
            Self::OtherInput => "decision-screen-input",
        }
    }
}

/// Whether automated `input` may reach a pane showing `text`. Only the cross-account
/// screens are judged; arrows always pass, since they confirm nothing.
pub fn decision_input_refusal(
    text: &str,
    input: &str,
    options: &ScreenReadOptions<'_>,
) -> Option<DecisionRefusal> {
    let named = name_provider_screen(
        text,
        &ScreenReadOptions {
            cross_account: CrossAccountPolicy::Ask,
            ..*options
        },
    )?;
    let decision = matches!(
        named.answer,
        ScreenAnswer::Report {
            reason: ReportReason::Decision,
            ..
        }
    );
    let copy = cross_account_copy(named.screen.id).filter(|_| decision)?;
    if input == ScreenKey::Down.bytes() || input == ScreenKey::Up.bytes() {
        return None;
    }
    if input.starts_with('\x1b') {
        return Some(DecisionRefusal::Escape);
    }
    if input == ScreenKey::Confirm.bytes() {
        return (choose_next_key(text, &copy) != Some(ScreenKey::Confirm))
            .then_some(DecisionRefusal::EnterOffAccepted);
    }
    Some(DecisionRefusal::OtherInput)
}

/// Whether a decision screen first seen at `held_since` has held the employee long enough
/// for the fresh-conversation fallback.
pub fn decision_hold_expired(held_since: u64, now: u64) -> bool {
    now.saturating_sub(held_since) >= DECISION_FRESH_AFTER_MS
}
