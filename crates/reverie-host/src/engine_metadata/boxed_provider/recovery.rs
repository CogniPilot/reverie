//! Recovery transport for one authorized boxed Office session.

mod decision;
mod release;
mod start;
pub use decision::{BoxedDecision, BoxedDecisionWatch, BoxedExpiredDecision};
pub use start::{FreshProviderProof, StartProgress};

use super::{
    BoxedProviderTarget, CancellationToken, EngineError, HOST, LiveBoxedProvider,
    PackagedBoxedObserver, Read, Result, installed_bootstrap, refused,
};
use crate::captured_client::{CapturedClient, Policy};
use reverie_contracts::{
    boxed_provider::{Incarnation, OriginalDecision, Pane, RecoveryReady, RecoveryStop},
    cli_launch::FreshClaudeLaunch,
};
use reverie_core::ids::{NativeOperationId, ProfileSessionId};
use reverie_store::{
    StoreError,
    boxed_recovery::{Attempt, Journal, OriginalProvider, Outcome, Phase, StopClaim, StopDispatch},
    terminal_receipts::InputOwner,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};

pub struct BoxedProviderRecovery {
    observer: PackagedBoxedObserver,
    effects: CapturedClient,
}

pub struct BoxedRecoveryScope<'a> {
    pub target: &'a BoxedProviderTarget,
    pub root: &'a Path,
    pub provider_source_digest: &'a str,
    pub deadline: Instant,
    pub cancellation: &'a CancellationToken,
}

pub struct BoxedStopIntent {
    pub decision: BoxedExpiredDecision,
    pub original_conversation: Option<ProfileSessionId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopProgress {
    Absent,
    AwaitingProof { signal_acknowledged: bool },
    Journaled(Phase),
}

#[derive(Debug)]
pub enum BoxedRecoveryError {
    Engine(EngineError),
    Store(StoreError),
}

enum RecoveryCommand<'a> {
    Dispatch(StopDispatch),
    Observe(&'a Attempt),
}

impl RecoveryCommand<'_> {
    fn attempt(&self) -> &Attempt {
        match self {
            Self::Dispatch(ticket) => ticket.attempt(),
            Self::Observe(attempt) => attempt,
        }
    }
}

impl From<EngineError> for BoxedRecoveryError {
    fn from(error: EngineError) -> Self {
        Self::Engine(error)
    }
}

impl From<StoreError> for BoxedRecoveryError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl BoxedProviderRecovery {
    pub fn open() -> Result<Self> {
        Ok(Self {
            observer: PackagedBoxedObserver::open()?,
            effects: CapturedClient::new(installed_bootstrap()?.into_command()),
        })
    }

    /// The actor supplies current authorization for this exact held decision.
    /// It renders the validated replacement for the conversation assigned by the journal.
    /// A previously dispatched stop only enters the observation path.
    pub fn stop(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        input: &InputOwner,
        intent: BoxedStopIntent,
        prepare_launch: impl FnOnce(&NativeOperationId) -> Option<FreshClaudeLaunch>,
        current: impl Fn() -> bool,
    ) -> std::result::Result<StopProgress, BoxedRecoveryError> {
        input.check(scope.root)?;
        if !intent.decision.current_at(Instant::now()) || !current() {
            return Err(refused().into());
        }
        let journal = scope.journal();
        let prior = journal.inspect()?;
        if let Some(prior) = prior.as_ref() {
            match prior.phase() {
                Phase::StopIssued => return self.observe_stop(scope, &journal, prior, &current),
                phase @ (Phase::Stopped
                | Phase::StartIssued
                | Phase::FreshObserved
                | Phase::Adopted) => {
                    return Ok(StopProgress::Journaled(phase));
                }
                Phase::Reserved | Phase::Finished | Phase::Abandoned => {}
            }
        }
        let unissued = prior
            .as_ref()
            .filter(|attempt| attempt.phase() == Phase::Reserved);
        let read = self.recheck_decision(scope, &intent.decision, &current);
        let (live, decision) = match (read, unissued) {
            (Ok(observed), _) => observed,
            (Err(_), Some(attempt)) => {
                return Ok(phase_progress(journal.abandon_unissued(attempt)?));
            }
            (Err(error), None) => return Err(error.into()),
        };
        let binding = OriginalProvider::for_stop(
            scope.target.probe.operation.clone(),
            intent.original_conversation,
            decision.binding,
            decision.original,
        );
        if let Some(attempt) = unissued
            && !attempt.matches_original(&binding)
        {
            return Ok(phase_progress(journal.abandon_unissued(attempt)?));
        }
        let completed = prior.as_ref().filter(|attempt| attempt.phase().terminal());
        let attempt =
            input.reserve_boxed_recovery(&scope.target.probe.session, &binding, completed)?;
        if attempt.phase() != Phase::Reserved {
            return Ok(phase_progress(attempt.phase()));
        }
        let conversation = attempt.fresh_conversation();
        let Some(launch) =
            prepare_launch(conversation).filter(|launch| launch.conversation() == conversation)
        else {
            return Ok(phase_progress(journal.abandon_unissued(&attempt)?));
        };
        let confirmed =
            self.observer
                .observe(scope.target, scope.deadline, scope.cancellation, &current);
        if confirmed.as_ref().ok() != Some(&live) || !current() {
            return Ok(phase_progress(journal.abandon_unissued(&attempt)?));
        }
        claim_and_dispatch(&journal, &attempt, &launch, |ticket| {
            self.dispatch_stop(scope, ticket, &current)
        })
        .map_err(Into::into)
    }

    /// Safe to call after a timeout or Office restart, including after the pane is dead.
    pub fn reconcile(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        input: &InputOwner,
        current: impl Fn() -> bool,
    ) -> std::result::Result<StopProgress, BoxedRecoveryError> {
        input.check(scope.root)?;
        if !current() {
            return Err(refused().into());
        }
        let journal = scope.journal();
        let Some(attempt) = journal.inspect()? else {
            return Ok(StopProgress::Absent);
        };
        if attempt.phase() != Phase::StopIssued {
            return Ok(phase_progress(attempt.phase()));
        }
        self.observe_stop(scope, &journal, &attempt, &current)
    }

    pub fn observe_decision(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        current: impl Fn() -> bool,
    ) -> Result<BoxedDecision> {
        self.read_decision(scope, &current)
            .map(|(_, decision)| decision)
    }

    fn recheck_decision(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        expected: &BoxedExpiredDecision,
        current: &impl Fn() -> bool,
    ) -> Result<(LiveBoxedProvider, BoxedDecision)> {
        let (live, decision) = self.read_decision(scope, current)?;
        expected
            .matches(&decision)
            .then_some((live, decision))
            .ok_or_else(refused)
    }

    fn read_decision(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        current: &impl Fn() -> bool,
    ) -> Result<(LiveBoxedProvider, BoxedDecision)> {
        let (live, selection) = self.observer.read_during_observation(
            scope.target,
            scope.deadline,
            scope.cancellation,
            current,
            |pane| {
                let args = scope
                    .target
                    .probe
                    .recovery_decision_arguments(&scope.target.container, pane)?;
                RecoveryReady::decode(&self.run(scope, args, current)?)
            },
        )?;
        let ready = selection.filter(|_| current()).ok_or_else(refused)?;
        let original = OriginalDecision::new(&live.pane, ready.selection()).ok_or_else(refused)?;
        let binding = scope.binding(&live.container, &original);
        let decision = BoxedDecision::new(original, binding, Instant::now());
        Ok((live, decision))
    }

    fn dispatch_stop(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        ticket: StopDispatch,
        current: &impl Fn() -> bool,
    ) -> bool {
        self.recovery_command(scope, RecoveryCommand::Dispatch(ticket), current)
            == Some(RecoveryStop::SignalAccepted)
    }

    fn observe_stop(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        journal: &Journal<'_>,
        attempt: &Attempt,
        current: &impl Fn() -> bool,
    ) -> std::result::Result<StopProgress, BoxedRecoveryError> {
        let report = self.recovery_command(scope, RecoveryCommand::Observe(attempt), current);
        settle_observation(journal, attempt, report, current).map_err(Into::into)
    }

    fn recovery_command(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        command: RecoveryCommand<'_>,
        current: &impl Fn() -> bool,
    ) -> Option<RecoveryStop> {
        let attempt = command.attempt();
        let original = attempt.original_decision()?;
        let target = scope.target;
        let before = self.inspect_container(scope, current)?;
        let pane = scope.original_pane(attempt, &before)?;
        let args = target.probe.recovery_stop_arguments(
            &target.container,
            &pane,
            attempt.fresh_conversation(),
            matches!(command, RecoveryCommand::Dispatch(_)).then(|| original.selection()),
        )?;
        let report = RecoveryStop::decode(&self.run(scope, args, current)?)?;
        (self.inspect_container(scope, current)? == before && current()).then_some(report)
    }

    fn inspect_container(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        current: &impl Fn() -> bool,
    ) -> Option<Incarnation> {
        if !current() {
            return None;
        }
        let wire = self
            .observer
            .engine
            .run_fixed(
                Read::Inspect.arguments(scope.target),
                scope.deadline,
                scope.cancellation,
            )
            .ok()?;
        scope.target.inspect(&wire).ok().filter(|_| current())
    }

    fn run(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        args: Vec<String>,
        current: &impl Fn() -> bool,
    ) -> Option<String> {
        if !current() {
            return None;
        }
        let arguments = ["--host", HOST]
            .map(OsString::from)
            .into_iter()
            .chain(args.into_iter().map(OsString::from))
            .collect();
        let reply = self
            .effects
            .run(
                arguments,
                scope.deadline,
                scope.cancellation,
                Policy {
                    maximum: Duration::from_secs(4),
                    maximum_output: 1024,
                    successful_exit: true,
                },
            )
            .ok()?;
        if !reply.stderr.is_empty() || !current() {
            return None;
        }
        String::from_utf8(reply.stdout).ok()
    }

    pub fn close(&self, deadline: Instant) -> Result<()> {
        let effects = self.effects.close(deadline).map_err(Into::into);
        self.observer.close(deadline).and(effects)
    }
}

fn claim_and_dispatch(
    journal: &Journal<'_>,
    attempt: &Attempt,
    launch: &FreshClaudeLaunch,
    dispatch: impl FnOnce(StopDispatch) -> bool,
) -> std::result::Result<StopProgress, StoreError> {
    Ok(match journal.claim_stop(attempt, launch)? {
        StopClaim::Dispatch(ticket) => StopProgress::AwaitingProof {
            signal_acknowledged: dispatch(ticket),
        },
        StopClaim::Observed(phase) => phase_progress(phase),
    })
}

fn settle_observation(
    journal: &Journal<'_>,
    attempt: &Attempt,
    report: Option<RecoveryStop>,
    current: &impl Fn() -> bool,
) -> std::result::Result<StopProgress, StoreError> {
    if report != Some(RecoveryStop::Stopped) || !current() {
        return Ok(phase_progress(Phase::StopIssued));
    }
    let phase = match journal.confirm_stopped(attempt)? {
        Outcome::Advanced => Phase::Stopped,
        Outcome::Observed(phase) => phase,
    };
    Ok(phase_progress(phase))
}

fn phase_progress(phase: Phase) -> StopProgress {
    match phase {
        Phase::StopIssued => StopProgress::AwaitingProof {
            signal_acknowledged: false,
        },
        _ => StopProgress::Journaled(phase),
    }
}

impl BoxedRecoveryScope<'_> {
    fn journal(&self) -> Journal<'_> {
        Journal::new(self.root, &self.target.probe.session)
    }

    fn original_pane(&self, attempt: &Attempt, incarnation: &Incarnation) -> Option<Pane> {
        let original = attempt.original_decision()?;
        attempt
            .binds_stop(
                &self.target.probe.session,
                &self.target.probe.operation,
                &self.binding(incarnation, original),
            )
            .then(|| original.pane())
            .flatten()
    }

    fn binding(&self, incarnation: &Incarnation, decision: &OriginalDecision) -> [u8; 32] {
        let target = self.target;
        let mut digest = Sha256::new();
        for value in [
            "reverie-boxed-recovery-binding-v2",
            target.container.as_str(),
            target.image.as_str(),
            &target.employee,
            &target.generation,
            &target.deployment,
            target.probe.session.as_str(),
            target.probe.operation.as_str(),
            target.probe.hooks.as_str(),
            target.probe.namespace.argument().unwrap_or_default(),
            self.provider_source_digest,
            incarnation.as_str(),
            decision.pane_wire(),
            decision.selection().argument(),
        ] {
            digest.update((value.len() as u64).to_be_bytes());
            digest.update(value.as_bytes());
        }
        digest.finalize().into()
    }
}

#[cfg(test)]
mod tests;
