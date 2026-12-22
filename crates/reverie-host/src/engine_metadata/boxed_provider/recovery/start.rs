//! Dispatch a fresh worker launch once, then reconcile it before Office adoption.
use super::{
    BoxedProviderRecovery, BoxedRecoveryError, BoxedRecoveryScope, LiveBoxedProvider,
    RecoveryCommand, refused,
};
use reverie_contracts::boxed_provider::{Hooks, RecoveryStart, RecoveryStop};
use reverie_store::{
    StoreError,
    boxed_recovery::{Attempt, Journal, Phase, StartClaim, StartDispatch},
    terminal_receipts::InputOwner,
};
use sha2::{Digest, Sha256};

pub enum StartProgress {
    Absent,
    AwaitingProof { spawn_acknowledged: bool },
    Journaled(Phase),
    Fresh(Box<FreshProviderProof>),
}

/// An independently observed, still-held replacement. The Office adopts this
/// exact provider and settles its tmux recovery settings before releasing input.
pub struct FreshProviderProof {
    attempt: Attempt,
    provider: LiveBoxedProvider,
}

impl FreshProviderProof {
    pub fn attempt(&self) -> &Attempt {
        &self.attempt
    }

    pub fn provider(&self) -> &LiveBoxedProvider {
        &self.provider
    }
}

impl BoxedProviderRecovery {
    pub fn start(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        input: &InputOwner,
        current: impl Fn() -> bool,
    ) -> std::result::Result<StartProgress, BoxedRecoveryError> {
        input.check(scope.root)?;
        if !current() {
            return Err(refused().into());
        }
        let journal = scope.journal();
        let Some(attempt) = journal.inspect()? else {
            return Ok(StartProgress::Absent);
        };
        match attempt.phase() {
            Phase::StartIssued | Phase::FreshObserved => {
                return self.observe_fresh(scope, &journal, &attempt, &current);
            }
            Phase::Stopped => {}
            phase => return Ok(start_progress(phase)),
        }
        if self.recovery_command(scope, RecoveryCommand::Observe(&attempt), &current)
            != Some(RecoveryStop::Stopped)
            || !current()
        {
            return Err(refused().into());
        }
        claim_and_start(&journal, &attempt, |ticket| {
            self.dispatch_start(scope, ticket, &current)
        })
        .map_err(Into::into)
    }

    /// Reconcile a start after losing its reply. This only reads the worker.
    pub fn reconcile_start(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        input: &InputOwner,
        current: impl Fn() -> bool,
    ) -> std::result::Result<StartProgress, BoxedRecoveryError> {
        input.check(scope.root)?;
        if !current() {
            return Err(refused().into());
        }
        let journal = scope.journal();
        let Some(attempt) = journal.inspect()? else {
            return Ok(StartProgress::Absent);
        };
        match attempt.phase() {
            Phase::StartIssued | Phase::FreshObserved => {
                self.observe_fresh(scope, &journal, &attempt, &current)
            }
            phase => Ok(start_progress(phase)),
        }
    }

    fn dispatch_start(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        ticket: StartDispatch,
        current: &impl Fn() -> bool,
    ) -> bool {
        self.send_start(scope, ticket, current) == Some(RecoveryStart::SpawnIssued)
    }

    fn send_start(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        ticket: StartDispatch,
        current: &impl Fn() -> bool,
    ) -> Option<RecoveryStart> {
        let attempt = ticket.attempt();
        let launch = attempt.launch()?;
        let generation = attempt.start_record()?.generation();
        let before = self.inspect_container(scope, current)?;
        let pane = scope.original_pane(attempt, &before)?;
        let args = scope.target.probe.recovery_start_arguments(
            &scope.target.container,
            &pane,
            attempt.fresh_conversation(),
            generation,
            Some(&launch),
        )?;
        let report = RecoveryStart::decode(&self.run(scope, args, current)?)?;
        (self.inspect_container(scope, current)? == before && current()).then_some(report)
    }

    fn observe_fresh(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        journal: &Journal<'_>,
        attempt: &Attempt,
        current: &impl Fn() -> bool,
    ) -> std::result::Result<StartProgress, BoxedRecoveryError> {
        let Some(provider) = self.read_fresh(scope, attempt, current) else {
            return Ok(awaiting_proof());
        };
        let binding = scope
            .fresh_binding(attempt, &provider.container, &provider.pane)
            .ok_or_else(refused)?;
        if !current() {
            return Err(refused().into());
        }
        let observed = journal.record_fresh_provider(
            attempt,
            binding,
            &provider.pane,
            &provider.container,
            scope.provider_source_digest,
        )?;
        if observed.phase() == Phase::FreshObserved && current() {
            return Ok(StartProgress::Fresh(Box::new(FreshProviderProof {
                attempt: observed,
                provider,
            })));
        }
        Ok(start_progress(observed.phase()))
    }

    fn read_fresh(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        attempt: &Attempt,
        current: &impl Fn() -> bool,
    ) -> Option<LiveBoxedProvider> {
        let generation = attempt.start_record()?.generation();
        let (live, report) = self.observer.with_provider(
            scope.target, scope.deadline, scope.cancellation, current, |container, pane| {
                let original = scope.original_pane(attempt, container)?;
                if pane.id != original.id || (pane.pid == original.pid && pane.start_ticks == original.start_ticks)
                    || !matches!(&pane.hooks, Hooks::Generation(hook) if hook.matches(generation.as_str()))
                {
                    return None;
                }
                let args = scope.target.probe.recovery_start_arguments(
                    &scope.target.container, &original, attempt.fresh_conversation(), generation, None,
                )?;
                RecoveryStart::decode(&self.run(scope, args, current)?)
            },
        ).ok()?;
        (report == Some(RecoveryStart::FreshProvider) && current()).then_some(live)
    }
}

fn claim_and_start(
    journal: &Journal<'_>,
    attempt: &Attempt,
    dispatch: impl FnOnce(StartDispatch) -> bool,
) -> std::result::Result<StartProgress, StoreError> {
    Ok(match journal.claim_start(attempt)? {
        StartClaim::Dispatch(ticket) => StartProgress::AwaitingProof {
            spawn_acknowledged: dispatch(ticket),
        },
        StartClaim::Observed(phase) => start_progress(phase),
    })
}

fn start_progress(phase: Phase) -> StartProgress {
    match phase {
        Phase::StartIssued | Phase::FreshObserved => awaiting_proof(),
        _ => StartProgress::Journaled(phase),
    }
}

fn awaiting_proof() -> StartProgress {
    StartProgress::AwaitingProof {
        spawn_acknowledged: false,
    }
}

impl BoxedRecoveryScope<'_> {
    pub(super) fn fresh_binding(
        &self,
        attempt: &Attempt,
        container: &super::Incarnation,
        pane: &super::Pane,
    ) -> Option<[u8; 32]> {
        let original = attempt.original_decision()?;
        let Hooks::Generation(hook) = &pane.hooks else {
            return None;
        };
        let mut digest = Sha256::new();
        digest.update(b"reverie-boxed-recovery-fresh-provider-v1");
        digest.update(self.binding(container, original));
        for value in [
            attempt.fresh_conversation().as_str(),
            &pane.id,
            &pane.start_ticks,
            hook.as_str(),
        ] {
            digest.update((value.len() as u64).to_be_bytes());
            digest.update(value.as_bytes());
        }
        digest.update(pane.pid.to_be_bytes());
        Some(digest.finalize().into())
    }
}

#[cfg(test)]
mod tests;
