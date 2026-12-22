//! Clear an owned goal on the same worker pane when assignments or billing require it.
use super::{
    Reconciler,
    billing::Account,
    submit::{Effect, START_RECEIPT, Visit, receipt_tag, wait_for_evidence},
};
use crate::owner_identity::now_ms;
use reverie_core::assignment_goal::{Indicator, prompt::GoalInput};
use reverie_host::engine_metadata::{GoalRead, WakeResult, WakeScope, WakeStep};
use reverie_store::{
    assignment_goals::PendingGoal,
    terminal_receipts::{self, Admission, GoalAction, GoalDraft, StagedGoal, State, Tag},
};
use serde_json::json;

pub(super) use terminal_receipts::CLEAR_CLIENT as CLEAR_RECEIPT;

impl Reconciler {
    pub(super) fn clear_goal(
        &self,
        visit: &Visit<'_>,
        pending: &PendingGoal,
        account: Option<&Account>,
    ) -> Option<()> {
        let (started_at, start) = pending.start_command()?;
        let command = GoalInput::Clear { started_at };
        let (tag, subject) = visit.tag(CLEAR_RECEIPT, started_at, command.as_str())?;
        if self.record_clear(visit, pending, &tag, &subject) {
            return Some(());
        }
        let visible_at = pending.visible_start(visit.now, visit.screen.indicator()?)?;
        let command = GoalInput::Clear {
            started_at: visible_at,
        };
        let reason = self.clear_reason(visit, pending, account)?;
        let original = receipt_tag(START_RECEIPT, started_at, &start);
        let predecessor =
            terminal_receipts::goal_history(&self.root, visit.session(), &original, &subject)
                .ok()??
                .latest;
        let scope = visit.scope();
        if self
            .terminal
            .run_goal(&scope, WakeStep::Inspect, command, || {
                self.visit_current(visit, None)
            })
            != WakeResult::Empty
        {
            return None;
        }
        let Admission::Reserved(reservation) = terminal_receipts::reserve_after(
            &self.root,
            visit.session(),
            tag.clone(),
            subject.clone(),
            &predecessor,
        )
        .ok()?
        else {
            return None;
        };
        let staged = StagedGoal {
            reservation,
            draft: GoalDraft {
                action: GoalAction::Clear,
                start: original,
                visible_at: Some(visible_at),
            },
        };
        let receipt = &staged.reservation;
        let reserved = || self.visit_current(visit, Some(receipt));
        let current = || reserved() && self.clear_reason(visit, pending, account).is_some();
        let outcome = self.dispatch_goal(
            visit.session(),
            &scope,
            command,
            &staged,
            &current,
            &reserved,
        );
        let action = match outcome {
            Effect::Unissued => {
                let _ = terminal_receipts::settle(&self.root, visit.session(), receipt, false);
                return None;
            }
            Effect::Submitted
                if self.clear_visible(&scope, &reserved)
                    && terminal_receipts::settle(&self.root, visit.session(), receipt, true)
                        .is_ok() =>
            {
                "assignment_goal_clear_submitted"
            }
            Effect::Submitted | Effect::Held => "assignment_goal_clear_held",
        };
        self.goal_audit(visit, action, json!({ "why": reason }));
        let _ = self.record_clear(visit, pending, &tag, &subject);
        Some(())
    }

    pub(super) fn clear_reason(
        &self,
        visit: &Visit<'_>,
        pending: &PendingGoal,
        account: Option<&Account>,
    ) -> Option<&'static str> {
        if !self.records.pending_current(pending).ok()? {
            return None;
        }
        if account.is_none_or(|account| !self.billing_permits_goal(visit, account)) {
            return Some("the plan may charge for additional goal turns");
        }
        self.records
            .no_open_assignments(pending)
            .ok()?
            .then_some("no open assignments")
    }

    pub(super) fn clear_visible(&self, scope: &WakeScope<'_>, current: &impl Fn() -> bool) -> bool {
        wait_for_evidence(scope, current, || {
            self.terminal
                .goal_observation(
                    scope.target,
                    scope.deadline,
                    scope.cancellation,
                    GoalRead::default(),
                    current,
                )
                .is_some_and(|(pane, screen)| {
                    &pane == scope.original && screen.indicator() == Some(Indicator::Absent)
                })
        })
    }

    pub(super) fn record_clear(
        &self,
        visit: &Visit<'_>,
        pending: &PendingGoal,
        tag: &Tag,
        subject: &str,
    ) -> bool {
        let confirmed = || {
            self.visit_current(visit, None)
                && terminal_receipts::lookup(&self.root, visit.session(), tag, subject)
                    .is_ok_and(|state| state == State::Confirmed)
        };
        if !confirmed() {
            return false;
        }
        let scope = visit.scope();
        let updated = self.records.confirm_clear(pending, now_ms(), || {
            self.terminal
                .observe(visit.target, scope.deadline, visit.cancel, confirmed)
                .as_ref()
                .ok()
                == Some(visit.pane)
        });
        if updated.is_ok_and(|updated| updated) {
            self.goal_audit(
                visit,
                "assignment_goal_cleared",
                json!({ "goalStartedAt": tag.seq }),
            );
            return true;
        }
        false
    }
}
