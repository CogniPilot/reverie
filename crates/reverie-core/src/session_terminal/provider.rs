//! Admit input to a confirmed existing provider while a launch remains held.

mod decision;
mod effects;
use decision::decide;
pub use decision::{
    Claim, Decision, HeldReason, NotRunning, Presence, ScreenEvidence, screen_evidence,
};
pub use effects::EffectDenial;

use super::{SessionTerminal, input::InputIdentity};
use crate::{terminal_input_receipts::InputSubject, terminal_pane::Liveness};
use std::sync::Arc;

const RECHECK_INTERVAL_MS: u64 = 15_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderHoldKind {
    LoadedIntent,
    Intrinsic,
}

impl ProviderHoldKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::LoadedIntent => "loaded-intent",
            Self::Intrinsic => "intrinsic",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "loaded-intent" => Some(Self::LoadedIntent),
            "intrinsic" => Some(Self::Intrinsic),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Recovery {
    kind: Option<ProviderHoldKind>,
    active: Option<Arc<()>>,
    presence: Option<(InputSubject, Presence)>,
    last: Option<Decision>,
    reviewed_at: Option<u64>,
}

#[derive(Clone)]
pub struct Check {
    generation: Arc<()>,
    subject: InputSubject,
    claim: Claim,
    pid: Option<f64>,
}

impl Check {
    pub fn same_read(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.generation, &other.generation)
    }
}

pub enum Step {
    Done(Decision),
    Read(Check),
}

pub struct Reading {
    pub before: Liveness,
    pub after: Liveness,
    pub screen: ScreenEvidence,
}

impl Recovery {
    pub(super) fn invalidate(&mut self) {
        self.active = None;
        self.presence = None;
        self.reviewed_at = None;
    }

    fn settle(&mut self, decision: Decision, subject: Option<InputSubject>) -> Decision {
        self.last = Some(decision);
        match decision {
            Decision::Confirmed(presence) => {
                if let Some(subject) = subject {
                    self.presence = Some((subject, presence));
                }
            }
            Decision::NotRunning(_) => self.presence = None,
            _ => {}
        }
        decision
    }
}

impl SessionTerminal {
    pub fn replace_provider_hold(&mut self, kind: Option<ProviderHoldKind>) {
        if self.provider.kind.is_some() || kind.is_some() {
            self.employee_recovery.replace_provider_hold();
            self.input_authority.revoke();
        }
        self.provider = Recovery {
            kind,
            ..Recovery::default()
        };
    }

    pub fn provider_hold_kind(&self) -> Option<ProviderHoldKind> {
        self.provider.kind
    }

    pub fn last_provider_check(&self) -> Option<Decision> {
        self.provider.last
    }

    /// Reserve a periodic review of the original hold and say whether it is the first.
    pub fn take_provider_recheck(&mut self, now: u64, input_held: bool) -> Option<bool> {
        if !input_held || self.provider.kind.is_none() {
            self.provider.reviewed_at = None;
            return None;
        }
        if self.provider.active.is_some()
            || self
                .provider
                .reviewed_at
                .is_some_and(|last| now.saturating_sub(last) < RECHECK_INTERVAL_MS)
        {
            return None;
        }
        Some(self.provider.reviewed_at.replace(now).is_none())
    }

    pub fn has_provider_presence(&self) -> bool {
        self.provider.presence.is_some()
    }

    pub fn provider_presence(&mut self, identity: Option<InputIdentity>) -> Option<Presence> {
        let (subject, presence) = self.provider.presence.as_ref()?;
        if self.observation_epoch().is_some()
            && self.exit().is_none()
            && self.input_authority.current(subject, identity)
        {
            return Some(*presence);
        }
        self.provider.presence = None;
        None
    }

    pub fn admits_provider_input(
        &mut self,
        engine_view: bool,
        identity: Option<InputIdentity>,
    ) -> bool {
        !self.stopped()
            && (self.provider.kind.is_none()
                || self.confirmed_engine_view(engine_view)
                || self.provider_presence(identity).is_some())
    }

    pub fn begin_provider_check(
        &mut self,
        claim: Claim,
        engine_view: bool,
        identity: Option<InputIdentity>,
    ) -> Step {
        self.provider.active = None;
        if self.provider.kind.is_none() {
            return Step::Done(Decision::NotHeld);
        }
        if claim == Claim::Withdraw {
            self.input_authority.revoke();
            return self.finish_without_read(Decision::NotRunning(NotRunning::OwnerAttested));
        }
        if self.stopped() {
            return self.finish_without_read(Decision::Held(HeldReason::NoTerminal));
        }
        if self.confirmed_engine_view(engine_view) {
            return self.finish_without_read(Decision::Confirmed(Presence::EngineView));
        }
        if self.closing() {
            return self.finish_without_read(Decision::Held(HeldReason::NoTerminal));
        }
        if self.lifecycle_in_flight() {
            return self.finish_without_read(Decision::Held(HeldReason::LifecycleInProgress));
        }
        if claim == Claim::Auto
            && self.has_provider_presence()
            && let Some(presence) = self.provider_presence(identity.clone())
        {
            return self.finish_without_read(Decision::Confirmed(presence));
        }
        self.start_provider_read(claim, identity)
    }

    fn start_provider_read(&mut self, claim: Claim, identity: Option<InputIdentity>) -> Step {
        let Some(pane) = identity.as_ref().and_then(InputIdentity::provider_pane) else {
            return self.finish_without_read(Decision::Held(HeldReason::NoTerminal));
        };
        let pid = pane.pid;
        let subject = self.input_authority.capture(identity);
        let generation = Arc::new(());
        self.provider.active = Some(Arc::clone(&generation));
        Step::Read(Check {
            generation,
            subject,
            claim,
            pid,
        })
    }

    pub fn finish_provider_check(
        &mut self,
        check: &Check,
        identity: Option<InputIdentity>,
        reading: Option<Reading>,
    ) -> Decision {
        if !self.provider_check_current(check) {
            return Decision::Held(HeldReason::PaneChanged);
        }
        self.provider.active = None;
        let decision = self.provider_check_decision(check, identity, reading);
        if matches!(decision, Decision::NotRunning(_)) {
            self.input_authority.revoke();
        }
        self.provider.settle(decision, Some(check.subject.clone()))
    }

    pub fn provider_check_current(&self, check: &Check) -> bool {
        self.provider
            .active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &check.generation))
    }

    pub fn discard_provider_check(&mut self, check: &Check) {
        if self.provider_check_current(check) {
            self.provider.active = None;
        }
    }

    fn provider_check_decision(
        &mut self,
        check: &Check,
        identity: Option<InputIdentity>,
        reading: Option<Reading>,
    ) -> Decision {
        if self.observation_epoch().is_none()
            || !self.input_authority.current(&check.subject, identity)
        {
            return Decision::Held(HeldReason::PaneChanged);
        }
        let Some(reading) = reading else {
            return Decision::Held(HeldReason::PaneUnreadable);
        };
        let pane_is_provider = self.can_observe_exit(true) && !self.worker_backed();
        decide(check.claim, check.pid, pane_is_provider, reading)
    }

    fn confirmed_engine_view(&self, current: bool) -> bool {
        self.provider.kind == Some(ProviderHoldKind::LoadedIntent) && current
    }

    fn finish_without_read(&mut self, decision: Decision) -> Step {
        Step::Done(self.provider.settle(decision, None))
    }
}

#[cfg(test)]
mod tests;
