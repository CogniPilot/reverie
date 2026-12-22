//! Submit new and replacement goals using durable terminal receipts.
use super::{CancellationToken, Reconciler, billing::Account, boxed_worker, registry_current};
use crate::owner_identity::now_ms;
use reverie_contracts::{
    boxed_provider::{GoalObservation, Hooks},
    docker_worker_selection::digest,
    terminal_api::input_fingerprint,
};
use reverie_core::assignment_goal::{
    GOAL_INPUT_WINDOW, Indicator,
    prompt::{GoalInput, InitialGoal},
};
use reverie_host::engine_metadata::{
    BoxedProviderTarget, GoalRead, LiveBoxedProvider, WakeResult, WakeScope, WakeStep,
};
use reverie_store::{
    assignment_goals::{GoalAttempt, TypedGoal},
    chat_audit,
    terminal_receipts::{self, Admission, GoalAction, GoalDraft, Reservation, StagedGoal, Tag},
};
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};

const STARTUP: Duration = Duration::from_secs(60);
pub(super) use terminal_receipts::START_CLIENT as START_RECEIPT;

pub(super) struct Visit<'a> {
    pub(super) selected: &'a boxed_worker::Candidate,
    pub(super) target: &'a BoxedProviderTarget,
    pub(super) pane: &'a LiveBoxedProvider,
    pub(super) screen: &'a GoalObservation,
    pub(super) cancel: &'a CancellationToken,
    pub(super) now: u64,
}

impl Visit<'_> {
    pub(super) fn session(&self) -> &str {
        &self.selected.binding().session_id
    }

    pub(super) fn employee(&self) -> Vec<u16> {
        self.selected.binding().employee_id.encode_utf16().collect()
    }

    pub(super) fn scope(&self) -> WakeScope<'_> {
        WakeScope {
            target: self.target,
            original: self.pane,
            provider: self.selected.provider(),
            deadline: Instant::now() + GOAL_INPUT_WINDOW,
            cancellation: self.cancel,
        }
    }

    pub(super) fn tag(&self, client: &str, at: u64, line: &str) -> Option<(Tag, String)> {
        Some((receipt_tag(client, at, line), self.subject()?))
    }

    pub(super) fn subject(&self) -> Option<String> {
        let binding = self.selected.binding();
        let Hooks::Generation(generation) = &self.pane.pane.hooks else {
            return None;
        };
        digest(
            &json!([
                START_RECEIPT,
                binding.employee_id,
                binding.session_id,
                binding.session_generation,
                binding.container_id,
                binding.credential_id,
                self.pane.container.as_str(),
                self.pane.pane.id,
                self.pane.pane.pid,
                self.pane.pane.start_ticks,
                generation.as_str(),
            ])
            .to_string(),
        )
        .ok()
    }
}

pub(super) fn receipt_tag(client: &str, at: u64, line: &str) -> Tag {
    let line = line.encode_utf16().collect::<Vec<_>>();
    Tag {
        client_id: client.into(),
        seq: at,
        fingerprint: input_fingerprint(&line, None, Some(true), true, false),
    }
}

impl Reconciler {
    pub(super) fn submit_goal(&self, visit: &Visit<'_>, account: &Account) -> Option<()> {
        if self.started.elapsed() < STARTUP
            || !self.goal_pace_available()
            || !self.billing_permits_goal(visit, account)
        {
            return None;
        }
        let scope = visit.scope();
        let attempt = self
            .records
            .propose_goal(visit.employee(), now_ms(), visit.screen.indicator()?)
            .ok()??;
        let typed = attempt.typed();
        let allow_extra = visit.selected.goal_extra_usage_allowed();
        let command = set_command(typed, allow_extra)?;
        let staged = self.reserve_goal(visit, &scope, command, typed)?;
        let receipt = &staged.reservation;
        let receipt_current = || self.visit_current(visit, Some(receipt));
        let current = || receipt_current() && self.billing_permits_goal(visit, account);
        if !self
            .records
            .record_attempt(&attempt, current)
            .unwrap_or(false)
        {
            let _ = terminal_receipts::settle(&self.root, visit.session(), receipt, false);
            return None;
        }
        let ready = || current() && self.records.attempt_current(&attempt).unwrap_or(false);
        let outcome = self.dispatch_goal(
            visit.session(),
            &scope,
            command,
            &staged,
            &ready,
            &receipt_current,
        );
        self.settle_goal(visit, &attempt, receipt, outcome);
        Some(())
    }

    fn reserve_goal(
        &self,
        visit: &Visit<'_>,
        scope: &WakeScope<'_>,
        command: GoalInput<'_>,
        typed: &TypedGoal,
    ) -> Option<StagedGoal> {
        let (tag, subject) = visit.tag(START_RECEIPT, typed.at(), command.as_str())?;
        let predecessor = typed
            .predecessor()
            .map(|(at, line)| receipt_tag(START_RECEIPT, at, line));
        let predecessor = match predecessor {
            Some(prior) => Some(
                terminal_receipts::goal_history(&self.root, visit.session(), &prior, &subject)
                    .ok()??
                    .latest,
            ),
            None => None,
        };
        let probe = match command {
            // An older laptop can start a goal but cannot clear it if billing changes.
            GoalInput::Start { .. } => GoalInput::Clear {
                started_at: visit.now,
            },
            _ => command,
        };
        let ready = || self.visit_current(visit, None);
        if self
            .terminal
            .run_goal(scope, WakeStep::Inspect, probe, ready)
            != WakeResult::Empty
        {
            return None;
        }
        match predecessor {
            Some(prior) => terminal_receipts::reserve_after(
                &self.root,
                visit.session(),
                tag.clone(),
                subject,
                &prior,
            ),
            None => terminal_receipts::reserve(&self.root, visit.session(), tag.clone(), subject),
        }
        .ok()
        .and_then(|admission| match admission {
            Admission::Reserved(reservation) => Some(StagedGoal {
                reservation,
                draft: GoalDraft {
                    action: GoalAction::Set,
                    start: tag,
                    visible_at: None,
                },
            }),
            _ => None,
        })
    }

    pub(super) fn billing_permits_goal(&self, visit: &Visit<'_>, account: &Account) -> bool {
        account.permits_goal(
            &self.usage,
            visit.screen,
            now_ms() as f64,
            self.money.limit_at(&account.units()),
            visit.selected.goal_extra_usage_allowed(),
        )
    }

    pub(super) fn visit_current(&self, visit: &Visit<'_>, receipt: Option<&Reservation>) -> bool {
        !visit.cancel.is_cancelled()
            && registry_current(&self.root, &self.data, &self.registry)
            && match receipt {
                Some(receipt) => {
                    boxed_worker::reserved_goal_candidate(&self.root, visit.session(), receipt)
                }
                None => boxed_worker::goal_candidate(&self.root, visit.session()),
            }
            .is_ok_and(|current| current.as_ref() == Some(visit.selected))
    }

    pub(super) fn dispatch_goal(
        &self,
        session: &str,
        scope: &WakeScope<'_>,
        prompt: GoalInput<'_>,
        staged: &StagedGoal,
        current: &impl Fn() -> bool,
        receipt_current: &impl Fn() -> bool,
    ) -> Effect {
        match self
            .terminal
            .run_goal(scope, WakeStep::Stage, prompt, current)
        {
            WakeResult::Refused => return Effect::Unissued,
            WakeResult::Issued => {}
            _ => return Effect::Held,
        }
        if terminal_receipts::save_staged_goal(&self.root, session, staged).is_err() {
            return Effect::Held;
        }
        self.enter_goal(session, scope, prompt, staged, current, receipt_current)
    }

    pub(super) fn enter_goal(
        &self,
        session: &str,
        scope: &WakeScope<'_>,
        prompt: GoalInput<'_>,
        staged: &StagedGoal,
        current: &impl Fn() -> bool,
        receipt_current: &impl Fn() -> bool,
    ) -> Effect {
        if !self.goal_evidence(scope, prompt, current, WakeResult::Present)
            || terminal_receipts::claim_goal_enter(&self.root, session, staged).is_err()
        {
            return Effect::Held;
        }
        match self
            .terminal
            .run_goal(scope, WakeStep::Enter, prompt, current)
        {
            WakeResult::Refused => {
                let _ = terminal_receipts::save_staged_goal(&self.root, session, staged);
            }
            WakeResult::Issued
                if self.goal_evidence(scope, prompt, receipt_current, WakeResult::Empty) =>
            {
                return Effect::Submitted;
            }
            _ => {}
        }
        Effect::Held
    }

    fn goal_evidence(
        &self,
        scope: &WakeScope<'_>,
        prompt: GoalInput<'_>,
        current: &impl Fn() -> bool,
        expected: WakeResult,
    ) -> bool {
        wait_for_evidence(scope, current, || {
            self.terminal
                .run_goal(scope, WakeStep::Inspect, prompt, current)
                == expected
        })
    }

    fn settle_goal(
        &self,
        visit: &Visit<'_>,
        attempt: &GoalAttempt,
        receipt: &Reservation,
        outcome: Effect,
    ) {
        let action = match outcome {
            Effect::Unissued => {
                let _ = self.records.forget_unissued(attempt);
                let _ = terminal_receipts::settle(&self.root, visit.session(), receipt, false);
                return;
            }
            Effect::Submitted
                if terminal_receipts::settle(&self.root, visit.session(), receipt, true)
                    .is_ok() =>
            {
                "assignment_goal_submitted"
            }
            Effect::Submitted | Effect::Held => "assignment_goal_submission_held",
        };
        self.note_goal_turn(receipt);
        self.audit_goal(visit, action, attempt.typed());
    }

    pub(super) fn confirm_goal(&self, visit: &Visit<'_>, typed: &TypedGoal) -> Option<()> {
        if !shows_goal(visit.screen.indicator()?, visit.now, typed) {
            return None;
        }
        let (tag, subject) = visit.tag(START_RECEIPT, typed.at(), typed.command())?;
        let latest = || {
            self.visit_current(visit, None)
                && terminal_receipts::latest_confirmed(&self.root, visit.session(), &tag, &subject)
                    .unwrap_or(false)
        };
        if !latest() {
            return None;
        }
        let scope = visit.scope();
        if self
            .records
            .confirm_goal(typed, || {
                latest()
                    && self
                        .terminal
                        .goal_observation(
                            visit.target,
                            scope.deadline,
                            visit.cancel,
                            GoalRead::default(),
                            latest,
                        )
                        .is_some_and(|(pane, screen)| {
                            &pane == visit.pane
                                && screen
                                    .indicator()
                                    .is_some_and(|goal| shows_goal(goal, now_ms(), typed))
                        })
            })
            .ok()?
        {
            let action = if typed.predecessor().is_some() {
                "assignment_goal_replaced"
            } else {
                "assignment_goal_set"
            };
            self.audit_goal(visit, action, typed);
            return Some(());
        }
        None
    }

    fn audit_goal(&self, visit: &Visit<'_>, action: &str, goal: &TypedGoal) {
        self.goal_audit(
            visit,
            action,
            json!({
                "text": goal.command().strip_prefix("/goal ").unwrap_or_default(),
                "replaces": goal.predecessor().map(|(at, _)| at),
            }),
        );
    }

    pub(super) fn goal_audit(&self, visit: &Visit<'_>, action: &str, detail: Value) {
        let audit = json!({
            "at": now_ms(), "admin": "office assignment goals", "action": action,
            "target": visit.selected.binding().employee_id,
            "detail": detail,
        });
        let _ = chat_audit::append(
            &self.root.join("chatrooms.json.audit.jsonl"),
            &audit.to_string(),
        );
    }
}

fn shows_goal(indicator: Indicator, now: u64, typed: &TypedGoal) -> bool {
    let Indicator::Active {
        max_age_ms: Some(age),
    } = indicator
    else {
        return false;
    };
    // The displayed age is rounded. Require evidence throwing out the earlier
    // goal, with room for time spent staging and entering its prompt.
    age >= now.saturating_sub(typed.started_at()) as f64 - 120_000.0
        && typed
            .previous_started_at()
            .is_none_or(|at| !indicator.covers_start(now, at.saturating_add(30_000)))
}

pub(super) fn set_command(typed: &TypedGoal, allow_extra: bool) -> Option<GoalInput<'_>> {
    let prompt = InitialGoal::parse(typed.command())?;
    Some(match typed.previous_started_at() {
        Some(started_at) => GoalInput::Replace {
            prompt,
            allow_extra,
            started_at,
        },
        None => GoalInput::Start {
            prompt,
            allow_extra,
        },
    })
}

pub(super) fn wait_for_evidence(
    scope: &WakeScope<'_>,
    current: &impl Fn() -> bool,
    observed: impl Fn() -> bool,
) -> bool {
    while current() && Instant::now() < scope.deadline {
        if observed() {
            return true;
        }
        thread::sleep(Duration::from_millis(150));
    }
    false
}

pub(super) enum Effect {
    Submitted,
    Unissued,
    Held,
}
