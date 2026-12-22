//! Observe owner-authorized startup decisions and initiate a journaled stop.
use super::{
    BoxedRecoveryScope, CancellationToken, DEADLINE, Driver, boxed_worker, provider_target,
};
use reverie_core::ids::ProfileSessionId;
use reverie_host::engine_metadata::{BoxedDecisionWatch, BoxedStopIntent};
use reverie_store::plan_move_journal::company::lock_provider_recovery;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Schedule {
    after: Option<ProfileSessionId>,
    watches: BTreeMap<ProfileSessionId, Watch>,
}

struct Watch {
    launch: boxed_worker::FreshLaunch,
    clock: BoxedDecisionWatch,
    sampled: Option<Instant>,
}

impl Schedule {
    fn next(&mut self, sessions: &[ProfileSessionId]) -> Option<ProfileSessionId> {
        self.watches
            .retain(|session, _| sessions.binary_search(session).is_ok());
        let start = sessions
            .partition_point(|session| self.after.as_ref().is_some_and(|after| session <= after));
        let next = sessions.get(start).or_else(|| sessions.first())?;
        self.after = Some(next.clone());
        Some(next.clone())
    }
}

impl Driver {
    pub(super) fn tick_fresh(&mut self, cancel: &CancellationToken) {
        let schedule = self
            .current(cancel)
            .then(|| boxed_worker::fresh_recovery_sessions(&self.root).ok())
            .flatten();
        let Some(sessions) = schedule else {
            self.initiation = Schedule::default();
            return;
        };
        if let Some(session) = self.initiation.next(&sessions) {
            let _ = self.sample_decision(&session, cancel);
        }
    }

    fn sample_decision(
        &mut self,
        session: &ProfileSessionId,
        cancel: &CancellationToken,
    ) -> Option<()> {
        let previous = self.initiation.watches.remove(session);
        let selected = boxed_worker::fresh_recovery_candidate(&self.root, session).ok()??;
        if selected.attempt().is_some() {
            return None;
        }
        let worker = selected.worker();
        let launch = worker.fresh_launch()?;
        let mut watch = previous
            .filter(|watch| &watch.launch == launch)
            .unwrap_or_else(|| Watch {
                launch: launch.clone(),
                clock: BoxedDecisionWatch::default(),
                sampled: None,
            });
        if watch
            .sampled
            .is_some_and(|sampled| sampled.elapsed() < SAMPLE_INTERVAL)
        {
            self.initiation.watches.insert(session.clone(), watch);
            return None;
        }
        let target = provider_target(&self.registry.lock().ok()?.config, worker)?;
        let scope = BoxedRecoveryScope {
            root: &self.root,
            target: &target,
            provider_source_digest: worker.provider_source_digest(),
            cancellation: cancel,
            deadline: Instant::now() + DEADLINE,
        };
        let current = || {
            self.current(cancel)
                && boxed_worker::fresh_recovery_candidate(&self.root, session).is_ok_and(
                    |candidate| candidate.is_some_and(|candidate| candidate.worker() == worker),
                )
        };
        watch.sampled = Some(Instant::now());
        let read = self.recovery.observe_decision(&scope, current).ok();
        let Some(decision) = watch.clock.observe(read) else {
            self.initiation.watches.insert(session.clone(), watch);
            return None;
        };
        let Some(plan) = lock_provider_recovery(&self.root).ok().flatten() else {
            self.initiation.watches.insert(session.clone(), watch);
            return None;
        };
        let stop_scope = BoxedRecoveryScope {
            deadline: Instant::now() + DEADLINE,
            ..scope
        };
        let _ = self.recovery.stop(
            &stop_scope,
            &self.data,
            BoxedStopIntent {
                decision,
                original_conversation: Some(launch.original_conversation().clone()),
            },
            |conversation| launch.render(conversation),
            || plan.check().is_ok() && current(),
        );
        let _ = plan.close();
        Some(())
    }
}
