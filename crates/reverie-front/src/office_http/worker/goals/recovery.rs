//! Finish an exact Office draft whose Enter is still unclaimed.
use super::{
    CancellationToken, OBSERVE, Reconciler,
    billing::Account,
    boxed_worker,
    clear::CLEAR_RECEIPT,
    provider_target, registry_current,
    submit::{Effect, Visit, set_command},
};
use crate::owner_identity::now_ms;
use reverie_core::assignment_goal::prompt::GoalInput;
use reverie_host::engine_metadata::{GoalRead, WakeResult, WakeStep};
use reverie_store::{
    assignment_goals::PendingGoal,
    terminal_receipts::{self, GoalAction, StagedGoal},
};
use serde_json::json;
use std::time::Instant;

impl Reconciler {
    pub(super) fn recover_goal(
        &self,
        session: &str,
        cancel: &CancellationToken,
        staged: &StagedGoal,
    ) -> Option<()> {
        let selected =
            boxed_worker::reserved_goal_candidate(&self.root, session, &staged.reservation)
                .ok()??;
        let current = || {
            !cancel.is_cancelled()
                && registry_current(&self.root, &self.data, &self.registry)
                && boxed_worker::reserved_goal_candidate(&self.root, session, &staged.reservation)
                    .is_ok_and(|candidate| candidate.as_ref() == Some(&selected))
        };
        let target = provider_target(&self.registry.lock().ok()?.config, &selected)?;
        let (pane, screen) = self.terminal.goal_observation(
            &target,
            Instant::now() + OBSERVE,
            cancel,
            GoalRead {
                billing: true,
                idle: false,
            },
            current,
        )?;
        let visit = Visit {
            selected: &selected,
            target: &target,
            pane: &pane,
            screen: &screen,
            cancel,
            now: now_ms(),
        };
        let account = selected
            .goal_subscription()
            .and_then(|subscription| Account::observe(&self.root, subscription));
        match staged.draft.action {
            GoalAction::Set => self.recover_set(&visit, staged, account.as_ref()?),
            GoalAction::Resume => self.recover_existing(&visit, staged, account.as_ref(), false),
            GoalAction::Clear => self.recover_existing(&visit, staged, account.as_ref(), true),
        }
    }

    fn recover_set(&self, visit: &Visit<'_>, staged: &StagedGoal, account: &Account) -> Option<()> {
        let typed = self.records.typed_goal(visit.employee()).ok()??;
        let (tag, subject) =
            visit.tag(&staged.draft.start.client_id, typed.at(), typed.command())?;
        if !staged.reservation.matches(&tag, &subject)
            || !self.turn_available(staged.reservation.operation_id())
            || !self.billing_permits_goal(visit, account)
        {
            return None;
        }
        let scope = visit.scope();
        let command = set_command(&typed, visit.selected.goal_extra_usage_allowed())?;
        let reserved = || self.visit_current(visit, Some(&staged.reservation));
        if self
            .terminal
            .run_goal(&scope, WakeStep::Inspect, command, reserved)
            != WakeResult::Present
        {
            return None;
        }
        let typed = self
            .records
            .retime_goal(&typed, now_ms(), reserved)
            .ok()??;
        let ready = || {
            reserved()
                && self.records.typed_current(&typed).unwrap_or(false)
                && self.billing_permits_goal(visit, account)
        };
        let outcome = self.enter_goal(visit.session(), &scope, command, staged, &ready, &reserved);
        self.finish_recovered(visit, staged, outcome, || true)
    }

    fn recover_existing(
        &self,
        visit: &Visit<'_>,
        staged: &StagedGoal,
        account: Option<&Account>,
        clear: bool,
    ) -> Option<()> {
        let pending = self.recovery_owner(visit, clear)?;
        let (at, line) = pending.start_command()?;
        let (start, subject) = visit.tag(&staged.draft.start.client_id, at, &line)?;
        if start != staged.draft.start {
            return None;
        }
        let started_at = staged.draft.visible_at?;
        let reserved = || self.visit_current(visit, Some(&staged.reservation));
        let scope = visit.scope();
        if clear {
            let command = GoalInput::Clear { started_at };
            let (tag, _) = visit.tag(CLEAR_RECEIPT, at, command.as_str())?;
            if !staged.reservation.matches(&tag, &subject) {
                return None;
            }
            let ready = || reserved() && self.clear_reason(visit, &pending, account).is_some();
            if !ready()
                || self
                    .terminal
                    .run_goal(&scope, WakeStep::Inspect, command, ready)
                    != WakeResult::Present
            {
                return None;
            }
            let outcome =
                self.enter_goal(visit.session(), &scope, command, staged, &ready, &reserved);
            self.finish_recovered(visit, staged, outcome, || {
                self.clear_visible(&scope, &reserved)
            })?;
            self.record_clear(visit, &pending, &tag, &subject);
            return Some(());
        }
        let account = account?;
        if !staged.reservation.matches_subject(&subject)
            || !self.turn_available(staged.reservation.operation_id())
        {
            return None;
        }
        let command = GoalInput::Resume {
            allow_extra: visit.selected.goal_extra_usage_allowed(),
            started_at,
        };
        let ready = || reserved() && self.resume_current(visit, &pending, account);
        if !ready()
            || self
                .terminal
                .run_goal(&scope, WakeStep::Inspect, command, ready)
                != WakeResult::Present
        {
            return None;
        }
        let outcome = self.enter_goal(visit.session(), &scope, command, staged, &ready, &reserved);
        self.finish_recovered(visit, staged, outcome, || true)
    }

    fn recovery_owner(&self, visit: &Visit<'_>, clear: bool) -> Option<PendingGoal> {
        let pending = self.records.pending(visit.employee()).ok()?;
        if pending.is_some() || !clear {
            return pending;
        }
        self.records
            .typed_goal(visit.employee())
            .ok()??
            .pending_clear()
    }

    fn finish_recovered(
        &self,
        visit: &Visit<'_>,
        staged: &StagedGoal,
        outcome: Effect,
        confirmed: impl FnOnce() -> bool,
    ) -> Option<()> {
        if !matches!(outcome, Effect::Submitted) {
            return None;
        }
        if staged.draft.action != GoalAction::Clear {
            self.note_goal_turn(&staged.reservation);
        }
        if !confirmed()
            || terminal_receipts::settle(&self.root, visit.session(), &staged.reservation, true)
                .is_err()
        {
            return None;
        }
        self.goal_audit(
            visit,
            "assignment_goal_line_resubmitted",
            json!({"operationId": staged.reservation.operation_id(), "action": staged.draft.action}),
        );
        Some(())
    }
}
