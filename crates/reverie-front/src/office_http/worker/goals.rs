//! Reconcile observed ownership on the standalone Office's live boxed laptops.
mod billing;
mod clear;
mod recovery;
mod resume;
mod submit;

use super::{
    CancellationToken, InputOwner, Registry, Runtime, Workers, boxed_worker, provider_target,
    registry_current, wake::WorkerLane,
};
use crate::owner_identity::now_ms;
use reverie_contracts::provider_usage::ScreenUsage;
use reverie_core::{
    assignment_goal::{Indicator, OFFICE_GOAL_SPACING, billing::Screen},
    plan_fallback::MoneyObservations,
};
use reverie_host::engine_metadata::{BoxedWake, GoalRead, LiveBoxedProvider};
use reverie_store::assignment_goals::{AssignmentGoals, PendingGoal, TypedGoal};
use reverie_store::{
    plan_fallback::PlanFallbackStore,
    terminal_receipts::{self, Reservation},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(2);
const OBSERVE: Duration = Duration::from_secs(8);

impl Workers {
    pub(in crate::office_http) fn start_goal_reconciliation(&self) -> Option<WorkerLane> {
        let runtime = self.runtime.as_ref()?.try_lock().ok()?;
        let reconciler = Reconciler::open(&runtime)?;
        Some(WorkerLane::start(move |cancel| reconciler.run(cancel)))
    }
}

struct Reconciler {
    root: PathBuf,
    data: Arc<InputOwner>,
    registry: Arc<Mutex<Registry>>,
    records: AssignmentGoals,
    usage: PlanFallbackStore,
    money: MoneyObservations,
    terminal: BoxedWake,
    started: Instant,
    after: String,
    active: HashMap<String, ActiveGoal>,
    last_goal_turn: RefCell<Option<(Instant, String)>>,
}

struct ActiveGoal {
    tracked: TrackedGoal,
    pane: LiveBoxedProvider,
}

struct TrackedGoal {
    pending: PendingGoal,
    idle: Option<resume::Idle>,
}

impl Reconciler {
    fn open(runtime: &Runtime) -> Option<Self> {
        Some(Self {
            root: runtime.root.clone(),
            data: runtime.data.clone(),
            registry: runtime.registry.clone(),
            records: AssignmentGoals::new(Some(runtime.root.clone())),
            usage: PlanFallbackStore::new(runtime.root.clone()),
            money: MoneyObservations::default(),
            terminal: BoxedWake::open().ok()?,
            started: Instant::now(),
            after: String::new(),
            active: HashMap::new(),
            last_goal_turn: RefCell::new(None),
        })
    }

    fn run(mut self, cancel: &CancellationToken) -> io::Result<()> {
        while !cancel.is_cancelled() {
            self.tick(cancel);
            if !cancel.is_cancelled() {
                thread::sleep(POLL);
            }
        }
        self.terminal
            .close(Instant::now() + POLL)
            .map_err(io::Error::other)
    }

    fn tick(&mut self, cancel: &CancellationToken) {
        if !registry_current(&self.root, &self.data, &self.registry) {
            self.active.clear();
            return;
        }
        let Ok(sessions) = boxed_worker::goal_sessions(&self.root) else {
            return;
        };
        self.active
            .retain(|session, _| sessions.binary_search(session).is_ok());
        let next = sessions
            .iter()
            .find(|session| session.as_str() > self.after.as_str())
            .or_else(|| sessions.first());
        if let Some(session) = next {
            self.after.clone_from(session);
            if self.reconcile(session, cancel).is_none()
                && let Some(active) = self.active.get_mut(session)
            {
                active.tracked.idle = None;
            }
        }
    }

    fn goal_pace_available(&self) -> bool {
        self.turn_available(None)
    }

    fn turn_available(&self, operation: Option<&str>) -> bool {
        self.last_goal_turn
            .borrow()
            .as_ref()
            .is_none_or(|(previous, id)| {
                previous.elapsed() >= OFFICE_GOAL_SPACING || operation == Some(id)
            })
    }

    fn note_goal_turn(&self, receipt: &Reservation) {
        if let Some(id) = receipt.operation_id() {
            self.last_goal_turn
                .replace(Some((Instant::now(), id.to_owned())));
        }
    }

    fn reconcile(&mut self, session: &str, cancel: &CancellationToken) -> Option<()> {
        if let Some(staged) = terminal_receipts::staged_goal(&self.root, session).ok()? {
            self.active.remove(session);
            return self.recover_goal(session, cancel, &staged);
        }
        let selected = boxed_worker::goal_candidate(&self.root, session).ok()??;
        let employee: Vec<_> = selected.binding().employee_id.encode_utf16().collect();
        let pending = self.records.pending(employee.clone()).ok().flatten();
        let typed = if pending.is_none() {
            self.records.typed_goal(employee).ok().flatten()
        } else {
            None
        };
        let billing = selected
            .goal_subscription()
            .and_then(|subscription| billing::Account::observe(&self.root, subscription));
        if pending.is_none() {
            self.active.remove(session);
            if typed.is_none() {
                billing.as_ref()?;
            }
        }
        let current = || {
            !cancel.is_cancelled()
                && registry_current(&self.root, &self.data, &self.registry)
                && boxed_worker::goal_candidate(&self.root, session)
                    .is_ok_and(|candidate| candidate.as_ref() == Some(&selected))
        };
        let target = provider_target(&self.registry.lock().ok()?.config, &selected)?;
        let deadline = Instant::now() + OBSERVE;
        let (pane, screen) = self.terminal.goal_observation(
            &target,
            deadline,
            cancel,
            GoalRead {
                billing: billing.is_some(),
                idle: pending.is_some(),
            },
            current,
        )?;
        let now = now_ms();
        if let Some(account) = billing.as_ref() {
            if screen.usage() == Some(ScreenUsage::Limit) {
                self.money
                    .note(account.units(), Screen::Limit, now as f64, None);
            }
            account.record(&self.usage, &screen, now as f64, || {
                current()
                    && self
                        .terminal
                        .observe(&target, deadline, cancel, current)
                        .as_ref()
                        .ok()
                        == Some(&pane)
            });
        }
        let visit = submit::Visit {
            selected: &selected,
            target: &target,
            pane: &pane,
            screen: &screen,
            cancel,
            now,
        };
        if let Some(typed) = typed {
            self.reconcile_typed(&visit, &typed, billing.as_ref());
            return Some(());
        }
        let Some(pending) = pending else {
            self.submit_goal(&visit, billing.as_ref()?);
            return Some(());
        };
        let tracked = self.reconcile_active(&visit, pending, billing.as_ref())?;
        if let Some(tracked) = tracked {
            self.active
                .insert(session.to_owned(), ActiveGoal { tracked, pane });
        } else {
            self.active.remove(session);
        }
        Some(())
    }

    fn reconcile_active(
        &self,
        visit: &submit::Visit<'_>,
        pending: PendingGoal,
        billing: Option<&billing::Account>,
    ) -> Option<Option<TrackedGoal>> {
        if self.clear_goal(visit, &pending, billing).is_some() {
            return Some(None);
        }
        let active = matches!(visit.screen.indicator()?, Indicator::Active { .. });
        if active
            && let Some(account) = billing
            && self.submit_goal(visit, account).is_some()
        {
            return Some(None);
        }
        // A new laptop can start with the same ownership record and no live
        // goal. Only follow a disappearance witnessed in the original pane.
        let before = self
            .active
            .get(visit.session())
            .filter(|before| before.tracked.pending == pending && &before.pane == visit.pane);
        if !active && before.is_none() {
            return Some(None);
        }
        let changed = self
            .records
            .reconcile_observed(&pending, visit.screen, visit.now as f64, || {
                self.visit_current(visit, None)
            })
            .ok()?;
        if !active || changed {
            return Some(None);
        }
        let mut idle = visit.screen.idle().map(|evidence| {
            resume::Idle::observe(
                before.and_then(|previous| previous.tracked.idle.as_ref()),
                evidence,
                visit.now,
            )
        });
        if let (Some(account), Some(stall)) = (billing, idle.as_ref())
            && self.resume_goal(visit, &pending, account, stall).is_some()
        {
            idle = None;
        }
        Some(Some(TrackedGoal { pending, idle }))
    }

    fn reconcile_typed(
        &self,
        visit: &submit::Visit<'_>,
        typed: &TypedGoal,
        billing: Option<&billing::Account>,
    ) {
        if self.confirm_goal(visit, typed).is_none()
            && let Some(pending) = typed.pending_clear()
        {
            self.clear_goal(visit, &pending, billing);
        }
    }
}
