//! Resume a stalled goal while the original pane and ownership still agree.
use super::{
    Reconciler,
    billing::Account,
    submit::{Effect, START_RECEIPT, Visit},
};
use reverie_contracts::boxed_provider::IdleEvidence;
use reverie_core::assignment_goal::{Stall, prompt::GoalInput};
use reverie_host::engine_metadata::{WakeResult, WakeStep};
use reverie_store::{
    assignment_goals::PendingGoal,
    terminal_receipts::{self, Admission, GoalAction, GoalDraft, StagedGoal},
};
use serde_json::json;

const MAX_SAMPLE_GAP_MS: u64 = 60_000;

pub(super) struct Idle {
    evidence: IdleEvidence,
    since: u64,
    last_seen: u64,
}

impl Idle {
    pub(super) fn observe(previous: Option<&Self>, evidence: &IdleEvidence, now: u64) -> Self {
        let since = previous
            .filter(|prior| {
                &prior.evidence == evidence
                    && now
                        .checked_sub(prior.last_seen)
                        .is_some_and(|gap| gap <= MAX_SAMPLE_GAP_MS)
            })
            .map_or(now, |prior| prior.since);
        Self {
            evidence: evidence.clone(),
            since,
            last_seen: now,
        }
    }
}

impl Reconciler {
    pub(super) fn resume_goal(
        &self,
        visit: &Visit<'_>,
        pending: &PendingGoal,
        account: &Account,
        idle: &Idle,
    ) -> Option<()> {
        let mut stall = Stall {
            idle_since: idle.since as f64,
            background: idle.evidence.background(),
            now: visit.now as f64,
            resumed: None,
        };
        if stall.due_at()? > stall.now
            || !self.goal_pace_available()
            || !self.records.pace_available(visit.now).ok()?
        {
            return None;
        }
        let (started_at, start) = pending.start_command()?;
        let visible_at = pending.visible_start(visit.now, visit.screen.indicator()?)?;
        let (original, subject) = visit.tag(START_RECEIPT, started_at, &start)?;
        let history =
            terminal_receipts::goal_history(&self.root, visit.session(), &original, &subject)
                .ok()??;
        stall.resumed = history.resumed;
        if stall.due_at()? > stall.now || !self.resume_current(visit, pending, account) {
            return None;
        }
        let scope = visit.scope();
        let command = GoalInput::Resume {
            allow_extra: visit.selected.goal_extra_usage_allowed(),
            started_at: visible_at,
        };
        if self
            .terminal
            .run_goal(&scope, WakeStep::Inspect, command, || {
                self.visit_current(visit, None)
            })
            != WakeResult::Empty
        {
            return None;
        }
        let tag = history.next_resume(visit.now);
        let Admission::Reserved(reservation) = terminal_receipts::reserve_after(
            &self.root,
            visit.session(),
            tag,
            subject,
            &history.latest,
        )
        .ok()?
        else {
            return None;
        };
        let staged = StagedGoal {
            reservation,
            draft: GoalDraft {
                action: GoalAction::Resume,
                start: original,
                visible_at: Some(visible_at),
            },
        };
        let receipt = &staged.reservation;
        let reserved = || self.visit_current(visit, Some(receipt));
        let current = || reserved() && self.resume_current(visit, pending, account);
        let action = match self.dispatch_goal(
            visit.session(),
            &scope,
            command,
            &staged,
            &current,
            &reserved,
        ) {
            Effect::Unissued => {
                let _ = terminal_receipts::settle(&self.root, visit.session(), receipt, false);
                return None;
            }
            Effect::Submitted
                if terminal_receipts::settle(&self.root, visit.session(), receipt, true)
                    .is_ok() =>
            {
                "assignment_goal_resumed"
            }
            Effect::Submitted | Effect::Held => "assignment_goal_resume_held",
        };
        self.note_goal_turn(receipt);
        self.goal_audit(
            visit,
            action,
            json!({
                "goalStartedAt": started_at,
                "background": idle.evidence.background(),
            }),
        );
        Some(())
    }

    pub(super) fn resume_current(
        &self,
        visit: &Visit<'_>,
        pending: &PendingGoal,
        account: &Account,
    ) -> bool {
        self.records.pending_current(pending).unwrap_or(false)
            && self.records.matches_assignments(pending).unwrap_or(false)
            && self.billing_permits_goal(visit, account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_age_requires_uninterrupted_samples_from_the_same_transcript() {
        let screen = IdleEvidence::new("a".repeat(64), false).unwrap();
        let before = Idle::observe(None, &screen, 100_000);
        let steady = Idle::observe(Some(&before), &screen, 104_000);
        assert_eq!(steady.since, 100_000);
        let gap = Idle::observe(Some(&steady), &screen, 170_000);
        assert_eq!(gap.since, 170_000);
        let changed = IdleEvidence::new("b".repeat(64), false).unwrap();
        let newer = Idle::observe(Some(&steady), &changed, 105_000);
        assert_eq!(newer.since, 105_000);
    }
}
