//! A positive paste receipt can authorize one Enter on the original pane.
use super::{
    DIRECTORY, INVALID, Reservation, Tag, decode, document, encode, read_ledger, validate,
};
use crate::{
    error::{Result, StoreFault, need},
    private_document::Edit,
    private_fs::Directory,
};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

pub const START_CLIENT: &str = "office-initial-assignment-goal-v1";
pub const CLEAR_CLIENT: &str = "office-clear-assignment-goal-v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GoalAction {
    Set,
    Clear,
    Resume,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GoalDraft {
    pub action: GoalAction,
    pub start: Tag,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_at: Option<u64>,
}

pub struct StagedGoal {
    pub reservation: Reservation,
    pub draft: GoalDraft,
}

impl GoalDraft {
    pub(super) fn belongs_to(&self, reservation: &Reservation) -> bool {
        let tag = &reservation.receipt.tag;
        if self.start.client_id != START_CLIENT {
            return false;
        }
        match self.action {
            GoalAction::Set => tag == &self.start && self.visible_at.is_none(),
            GoalAction::Clear => {
                tag.client_id == CLEAR_CLIENT
                    && tag.seq == self.start.seq
                    && self.visible_at.is_some_and(|at| at > 0)
            }
            GoalAction::Resume => {
                super::goal::resume_tag(&self.start, tag.seq).is_ok_and(|expected| &expected == tag)
                    && tag.seq > self.start.seq
                    && self.visible_at.is_some_and(|at| at > 0)
            }
        }
    }
}

impl Reservation {
    pub fn matches(&self, tag: &Tag, subject: &str) -> bool {
        self.receipt.tag == *tag && self.matches_subject(subject)
    }

    pub fn matches_subject(&self, subject: &str) -> bool {
        self.receipt.subject == subject
    }
}

pub fn staged_goal(root: &Path, session: &str) -> Result<Option<StagedGoal>> {
    let ledger = read_ledger(root, session)?;
    Ok(ledger
        .pending
        .zip(ledger.staged_goal)
        .map(|(reservation, draft)| StagedGoal { reservation, draft }))
}

/// Record a proved stage or rearm after a definite refusal before Enter.
pub fn save_staged_goal(root: &Path, session: &str, staged: &StagedGoal) -> Result<()> {
    edit(root, session, staged, false)
}

/// Consume the staged proof before dispatch. An uncertain Enter is never rearmed.
pub fn claim_goal_enter(root: &Path, session: &str, staged: &StagedGoal) -> Result<()> {
    edit(root, session, staged, true)
}

fn edit(root: &Path, session: &str, staged: &StagedGoal, claim: bool) -> Result<()> {
    let receipt = &staged.reservation.receipt;
    validate(session, &receipt.tag, &receipt.subject)?;
    validate(session, &staged.draft.start, &receipt.subject)?;
    need(
        staged.draft.belongs_to(&staged.reservation),
        StoreFault::Changed,
    )?;
    let leaf = format!("{session}.json");
    let dir = Directory::open(&root.join(DIRECTORY))?;
    document(&leaf, &format!(".terminal-input-{leaf}.lock")).update_from(
        dir,
        Duration::ZERO,
        |before| {
            let mut ledger = decode(before.existing())?;
            if ledger.pending.as_ref() != Some(&staged.reservation) {
                return Err(INVALID);
            }
            if claim {
                need(
                    ledger.staged_goal.as_ref() == Some(&staged.draft),
                    StoreFault::Changed,
                )?;
                ledger.staged_goal = None;
            } else {
                need(ledger.staged_goal.is_none(), StoreFault::Changed)?;
                ledger.staged_goal = Some(staged.draft.clone());
            }
            Ok(Edit::Replace(encode(&ledger)?, ()))
        },
    )
}
