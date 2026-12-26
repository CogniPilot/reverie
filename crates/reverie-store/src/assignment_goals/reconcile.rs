//! Reconcile a saved goal against scoped evidence from a live worker.
use super::{AssignmentGoals, GOALS, INVALID, Location, encode, read, record};
use crate::{
    board,
    error::{Result, StoreFault, need},
    private_fs::Directory,
};
use reverie_contracts::{boxed_provider::GoalObservation, js_json::Value};
use reverie_core::assignment_goal::{Desired, Indicator, Observation, Plan, State, Update};
use std::{path::Path, time::Duration};

#[derive(PartialEq)]
pub struct PendingGoal {
    pub(super) employee: Vec<u16>,
    pub(super) original: Value,
}

impl AssignmentGoals {
    pub fn matches_assignments(&self, pending: &PendingGoal) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        let view = record::View::get(&pending.original).ok_or(INVALID)?;
        super::attempt::board_matches(root, &pending.employee, view.record().goal)
    }

    /// Capture ownership before looking in the worker. A newer record cannot be reconciled with old evidence.
    pub fn pending(&self, employee: Vec<u16>) -> Result<Option<PendingGoal>> {
        let Some(original) = self.get_value(&employee)? else {
            return Ok(None);
        };
        let record = record::View::get(&original).ok_or(INVALID)?;
        // A proposed goal can survive a lost paste or Enter receipt. Its record
        // needs the original submission proof before a boxed observation can own it.
        Ok((record.state == State::Set).then_some(PendingGoal { employee, original }))
    }

    /// Update the ownership record after both the worker and the original record still agree.
    pub fn reconcile_observed(
        &self,
        pending: &PendingGoal,
        screen: &GoalObservation,
        now: f64,
        current: impl FnOnce() -> bool,
    ) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        let Some(next) = pending.transition(root, screen, now)? else {
            return Ok(false);
        };
        self.replace_pending(root, pending, &next, || {
            need(current(), StoreFault::Changed)?;
            need(
                pending.transition(root, screen, now)?.as_ref() == Some(&next),
                StoreFault::Changed,
            )
        })
    }

    pub fn pending_current(&self, pending: &PendingGoal) -> Result<bool> {
        Ok(self.get_value(&pending.employee)?.as_ref() == Some(&pending.original))
    }

    pub fn no_open_assignments(&self, pending: &PendingGoal) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        Ok(board::read_existing_issues(root)?
            .is_some_and(|board| board.goal_prompt(&pending.employee).is_none()))
    }

    /// Record the completed clear without changing another goal saved while it ran.
    pub fn confirm_clear(
        &self,
        pending: &PendingGoal,
        now: u64,
        current: impl FnOnce() -> bool,
    ) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        let record = record::View::get(&pending.original).ok_or(INVALID)?;
        let mut goal = record.record().goal;
        goal.at = now as f64;
        let next = record::updated(
            Update {
                goal,
                state: State::Cleared,
            },
            goal.at,
        );
        self.replace_pending(root, pending, &next, || {
            need(current(), StoreFault::Changed)
        })
    }

    fn replace_pending(
        &self,
        root: &Path,
        pending: &PendingGoal,
        next: &Value,
        verify: impl FnOnce() -> Result<()>,
    ) -> Result<bool> {
        GOALS.transact(
            Directory::open_owner_writable(root)?,
            Duration::from_millis(250),
            |dir, lock, issued| {
                let snapshot = GOALS.load(dir)?;
                let mut all = read(&snapshot)?;
                if all.get_units(&pending.employee) != Some(&pending.original) {
                    return Ok(false);
                }
                all.insert(pending.employee.clone(), next.clone());
                GOALS.publish_checked(dir, lock, &snapshot, &encode(all), issued, verify)?;
                Ok(true)
            },
        )
    }
}

impl PendingGoal {
    /// Older records can be read, but a write also needs the corresponding pane receipt.
    pub fn start_command(&self) -> Option<(u64, String)> {
        record::View::get(&self.original)?.start_command()
    }

    pub fn visible_start(&self, now: u64, indicator: Indicator) -> Option<u64> {
        let view = record::View::get(&self.original)?;
        let record = view.record();
        record
            .previous
            .into_iter()
            .chain([record.goal])
            .map(|goal| goal.at as u64)
            .find(|&at| indicator.covers_start(now, at))
    }

    fn transition(&self, root: &Path, screen: &GoalObservation, now: f64) -> Result<Option<Value>> {
        let Some(indicator) = screen.indicator() else {
            return Ok(None);
        };
        let view = record::View::get(&self.original).ok_or(INVALID)?;
        let board = board::read_issues(root)?;
        let prompt = board.goal_prompt(&self.employee);
        let desired = prompt.as_ref().map(|prompt| Desired {
            text: &prompt.text,
            items: &prompt.items,
            total: prompt.total,
            key: &prompt.key,
        });
        let plan = Observation {
            desired,
            record: Some(view.record()),
            indicator,
            now,
            new_conversation_at: 0.0,
            seen_set_at: None,
            lost_to_sign_in: false,
        }
        .plan();
        Ok(match plan {
            Plan::Wait { update, .. } | Plan::Leave { update, .. } => {
                update.map(|update| record::updated(update, view.input_at()))
            }
            Plan::Set { .. } | Plan::Clear => None,
        })
    }
}
