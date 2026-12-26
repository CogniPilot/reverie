//! A resumed goal retains the ownership of its original terminal submission.
use super::{Receipt, Tag, read_ledger, validate};
use crate::error::{Result, StoreError, StoreFault};
use reverie_contracts::docker_worker_selection::digest;
use reverie_core::assignment_goal::{Resume, prompt::resume_line};
use serde_json::json;
use std::path::Path;

const CLIENT: &str = "office-resume-assignment-goal-v1";

pub struct GoalHistory {
    pub latest: Tag,
    pub resumed: Option<Resume>,
    fingerprint: String,
}

impl GoalHistory {
    pub fn next_resume(&self, at: u64) -> Tag {
        Tag {
            client_id: CLIENT.into(),
            seq: at,
            fingerprint: self.fingerprint.clone(),
        }
    }
}

/// Resolve an uninterrupted run of Office inputs for this goal and pane.
/// A competing, uncertain or retired write cannot prove goal ownership.
pub fn goal_history(
    root: &Path,
    session: &str,
    start: &Tag,
    subject: &str,
) -> Result<Option<GoalHistory>> {
    validate(session, start, subject)?;
    let ledger = read_ledger(root, session)?;
    if ledger.pending.is_some() {
        return Ok(None);
    }
    let Some(last) = ledger.recent.last() else {
        return Ok(None);
    };
    let fingerprint = resume_fingerprint(start)?;
    let original = |row: &Receipt| row.tag == *start && row.subject == subject;
    if original(last) {
        return Ok(Some(GoalHistory {
            latest: start.clone(),
            resumed: None,
            fingerprint,
        }));
    }
    let continued = |row: &Receipt| {
        row.subject == subject
            && row.tag.client_id == CLIENT
            && row.tag.fingerprint == fingerprint
            && row.tag.seq > start.seq
    };
    if !continued(last) {
        return Ok(None);
    }
    let tail_index = match ledger.recent.iter().rposition(|row| !continued(row)) {
        Some(index) if original(&ledger.recent[index]) => index + 1,
        Some(_) => return Ok(None),
        // Every resume was reserved against the latest receipt for this goal.
        // The original may have aged out of the bounded history.
        None => 0,
    };
    let resumed = ledger.recent[tail_index..]
        .iter()
        .fold(None, |prior, receipt| {
            let at = receipt.tag.seq as f64;
            Some(Resume::sent(at, at, prior))
        });
    Ok(Some(GoalHistory {
        latest: last.tag.clone(),
        resumed,
        fingerprint,
    }))
}

pub(super) fn resume_tag(start: &Tag, at: u64) -> Result<Tag> {
    Ok(Tag {
        client_id: CLIENT.into(),
        seq: at,
        fingerprint: resume_fingerprint(start)?,
    })
}

fn resume_fingerprint(start: &Tag) -> Result<String> {
    digest(
        &json!([
            CLIENT,
            start.client_id,
            start.seq,
            start.fingerprint,
            resume_line()
        ])
        .to_string(),
    )
    .map_err(|_| StoreError::Refused(StoreFault::Changed))
}
