//! Observe version-bound resolutions from the installed attention journal.
use super::{
    ChatProof,
    agent_messages::AgentRoom,
    named_record,
    pages::{NoticeAudience, Row},
    proof::selected_message,
};
use crate::{
    chat_notice::{
        Disposition, Observation, Recipient, Reference, observe_installed, source_digest,
    },
    error::Result,
};
use rusqlite::Connection;
use std::{collections::HashMap, path::Path};

pub(super) struct Notices {
    observation: Observation,
    recipient: Recipient,
}

impl Notices {
    pub(super) fn read(root: &Path, employee: &str) -> Result<Self> {
        Ok(Self {
            observation: observe_installed(root)?,
            recipient: Recipient::primary_employee(employee),
        })
    }

    pub(super) fn scan<'a>(&'a self, db: &'a Connection, audience: NoticeAudience<'a>) -> Scan<'a> {
        Scan {
            notices: self,
            db,
            audience,
            replacements: HashMap::new(),
            limited: false,
        }
    }

    pub(super) fn current(&self, root: &Path) -> bool {
        self.observation.is_current(root)
    }
}

pub(super) struct Budget {
    pub(super) rows: usize,
    pub(super) bytes: usize,
}

impl Budget {
    pub(super) fn take(&mut self, bytes: usize) -> bool {
        if self.rows == 0 || bytes > self.bytes {
            return false;
        }
        self.rows -= 1;
        self.bytes -= bytes;
        true
    }
}

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) disposition: Option<Disposition>,
    pub(super) has_records: bool,
    pub(super) matching: bool,
}

pub(super) struct Scan<'a> {
    notices: &'a Notices,
    db: &'a Connection,
    audience: NoticeAudience<'a>,
    replacements: HashMap<Reference, bool>,
    limited: bool,
}

impl Scan<'_> {
    pub(super) fn audience(&self) -> &NoticeAudience<'_> {
        &self.audience
    }

    pub(super) fn limited(&self) -> bool {
        self.limited
    }

    pub(super) fn evidence(
        &mut self,
        source: (&str, &str),
        revision: [u8; 32],
        digest: impl FnOnce() -> Option<String>,
        proof: &mut ChatProof,
        budget: &mut Budget,
    ) -> Evidence {
        let room: Vec<_> = source.0.encode_utf16().collect();
        let id: Vec<_> = source.1.encode_utf16().collect();
        let mut records = self
            .notices
            .observation
            .state
            .source(&self.notices.recipient, &room, &id)
            .rev()
            .peekable();
        if records.peek().is_none() {
            return Evidence::default();
        }
        let Some(record) =
            digest().and_then(|digest| records.find(|record| record.source_digest() == digest))
        else {
            return Evidence {
                disposition: None,
                has_records: true,
                matching: false,
            };
        };
        let resolved = match record.disposition() {
            Disposition::Handled | Disposition::Stale => true,
            Disposition::Superseded => record.replacement().is_some_and(|replacement| {
                self.replacement_current(source, replacement, proof, budget)
            }),
        };
        if resolved {
            proof.message(source.0, source.1, revision);
        }
        Evidence {
            disposition: resolved.then(|| record.disposition()),
            has_records: true,
            matching: true,
        }
    }

    fn replacement_current(
        &mut self,
        source: (&str, &str),
        replacement: &Reference,
        proof: &mut ChatProof,
        budget: &mut Budget,
    ) -> bool {
        let Some((room, id)) = replacement.target() else {
            return false;
        };
        if source == (room.as_str(), id.as_str()) {
            return false;
        }
        if let Some(&current) = self.replacements.get(replacement) {
            return current;
        }
        let current = current_replacement(
            self.db,
            (&room, &id),
            replacement.digest(),
            &self.audience,
            proof,
            budget,
        )
        .unwrap_or(None);
        self.limited |= current.is_none();
        let current = current.unwrap_or(false);
        self.replacements.insert(replacement.clone(), current);
        current
    }
}

fn current_replacement(
    db: &Connection,
    target: (&str, &str),
    digest: &str,
    audience: &NoticeAudience<'_>,
    proof: &mut ChatProof,
    budget: &mut Budget,
) -> std::result::Result<Option<bool>, super::Error> {
    let (room, id) = target;
    if budget.rows == 0 {
        return Ok(None);
    }
    let Some((_, metadata)) = named_record(db, room)? else {
        return Ok(Some(false));
    };
    let room_record: AgentRoom = serde_json::from_str(&metadata)?;
    let Some(raw) = selected_message(db, room, id)? else {
        return Ok(Some(false));
    };
    if !budget.take(metadata.len() + raw.len()) {
        return Ok(None);
    }
    let row = Row::from_raw(room, id, None, &raw)?;
    if !audience.allows(&room_record, &row)? || source_digest(row.body()).as_deref() != Some(digest)
    {
        return Ok(Some(false));
    }
    proof.room(room, &metadata);
    proof.message(room, id, row.digest());
    Ok(Some(true))
}
