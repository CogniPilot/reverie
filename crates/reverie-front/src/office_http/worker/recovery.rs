//! Resume already authorized boxed recovery from its Office-owned journal.
mod initiate;

use super::{
    CancellationToken, InputOwner, Registry, Runtime, WorkerLane, Workers, provider_target,
    registry_current,
};
use reverie_core::ids::ProfileSessionId;
use reverie_host::engine_metadata::{BoxedProviderRecovery, BoxedRecoveryScope, StartProgress};
use reverie_store::{
    boxed_recovery::{self, Phase},
    boxed_worker,
    plan_move_journal::company::lock_provider_recovery,
};
use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(2);
const DEADLINE: Duration = Duration::from_secs(8);

impl Workers {
    pub(in crate::office_http) fn start_boxed_recovery(
        &self,
        paired_writer: bool,
    ) -> Option<WorkerLane> {
        let runtime = self.runtime.as_ref()?.try_lock().ok()?;
        let driver = Driver::open(&runtime)?;
        Some(WorkerLane::start(move |cancel| {
            driver.run(cancel, paired_writer)
        }))
    }
}

struct Driver {
    root: PathBuf,
    data: Arc<InputOwner>,
    registry: Arc<Mutex<Registry>>,
    recovery: BoxedProviderRecovery,
    after: Option<ProfileSessionId>,
    initiation: initiate::Schedule,
}

impl Driver {
    fn open(runtime: &Runtime) -> Option<Self> {
        Some(Self {
            root: runtime.root.clone(),
            data: runtime.data.clone(),
            registry: runtime.registry.clone(),
            recovery: BoxedProviderRecovery::open().ok()?,
            after: None,
            initiation: initiate::Schedule::default(),
        })
    }

    fn run(mut self, cancel: &CancellationToken, paired_writer: bool) -> io::Result<()> {
        while !cancel.is_cancelled() {
            self.tick(cancel);
            // The paired console still publishes the new saved session.
            if paired_writer {
                self.tick_fresh(cancel);
            }
            if !cancel.is_cancelled() {
                thread::sleep(POLL);
            }
        }
        self.recovery
            .close(Instant::now() + POLL)
            .map_err(io::Error::other)
    }

    fn current(&self, cancel: &CancellationToken) -> bool {
        !cancel.is_cancelled() && registry_current(&self.root, &self.data, &self.registry)
    }

    fn tick(&mut self, cancel: &CancellationToken) {
        if !self.current(cancel) {
            return;
        }
        let Ok(sessions) = boxed_recovery::journal_sessions(&self.root) else {
            return;
        };
        let start = sessions
            .partition_point(|session| self.after.as_ref().is_some_and(|after| session <= after));
        self.after = None;
        for session in &sessions[start..] {
            if cancel.is_cancelled() {
                break;
            }
            if self.step(session, cancel).is_some() {
                self.after = Some(session.clone());
                break;
            }
        }
    }

    fn step(&self, session: &ProfileSessionId, cancel: &CancellationToken) -> Option<()> {
        let journal = boxed_recovery::Journal::new(&self.root, session);
        let attempt = journal.inspect().ok()??;
        let phase = attempt.phase();
        if phase == Phase::Reserved && self.current(cancel) {
            // No stop ticket was issued. The original provider remains in
            // place and an interrupted preflight must not hold its input.
            journal.abandon_unissued(&attempt).ok()?;
            return Some(());
        }
        if !matches!(
            phase,
            Phase::StopIssued
                | Phase::Stopped
                | Phase::StartIssued
                | Phase::FreshObserved
                | Phase::Adopted
        ) {
            return None;
        }
        if matches!(phase, Phase::FreshObserved | Phase::Adopted)
            && !boxed_recovery::publication_observed(&self.root, &attempt).ok()?
        {
            return None;
        }
        let plan = lock_provider_recovery(&self.root).ok()??;
        let selected = boxed_worker::recovery_candidate(&self.root, session).ok()??;
        if selected.attempt() != Some(&attempt) {
            return None;
        }
        let target = provider_target(&self.registry.lock().ok()?.config, selected.worker())?;
        let scope = BoxedRecoveryScope {
            root: &self.root,
            target: &target,
            provider_source_digest: selected.worker().provider_source_digest(),
            cancellation: cancel,
            deadline: Instant::now() + DEADLINE,
        };
        let current = || {
            plan.check().is_ok()
                && self.current(cancel)
                && boxed_worker::recovery_candidate(&self.root, session).is_ok_and(|candidate| {
                    candidate.is_some_and(|candidate| selected.same_recovery(&candidate))
                })
        };
        match phase {
            Phase::StopIssued => {
                let _ = self.recovery.reconcile(&scope, &self.data, current);
            }
            Phase::Stopped => {
                let _ = self.recovery.start(&scope, &self.data, current);
            }
            Phase::StartIssued => {
                let _ = self.recovery.reconcile_start(&scope, &self.data, current);
            }
            Phase::FreshObserved => {
                let _ = self.observe_adoption(session, &scope, current);
            }
            Phase::Adopted => self.cleanup(&scope, current),
            _ => return None,
        }
        let _ = plan.close();
        Some(())
    }

    fn observe_adoption(
        &self,
        session: &ProfileSessionId,
        scope: &BoxedRecoveryScope<'_>,
        current: impl Fn() -> bool,
    ) -> Option<()> {
        let StartProgress::Fresh(proof) = self
            .recovery
            .reconcile_start(scope, &self.data, &current)
            .ok()?
        else {
            return None;
        };
        let attempt = proof.attempt();
        let binding = attempt.start_record()?.provider_binding()?;
        if !current() {
            return None;
        }
        let journal = boxed_recovery::Journal::new(&self.root, session);
        journal.record_adoption(attempt, binding).ok()?;
        Some(())
    }

    fn cleanup(&self, scope: &BoxedRecoveryScope<'_>, current: impl Fn() -> bool) {
        let authorized = |attempt: &boxed_recovery::Attempt| {
            current() && boxed_recovery::publication_observed(&self.root, attempt).unwrap_or(false)
        };
        if matches!(
            self.recovery
                .reconcile_cleanup(scope, &self.data, authorized),
            Ok(Some(Phase::Adopted))
        ) {
            let _ = self.recovery.cleanup_adopted(scope, &self.data, authorized);
        }
    }
}
