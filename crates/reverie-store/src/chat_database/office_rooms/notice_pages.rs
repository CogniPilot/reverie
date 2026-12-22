//! Read-only worker notice pages from the committed conversation and disposition stores.
mod project;
mod sources;

use super::{
    ChatProof, Error,
    agent_messages::AgentRoom,
    named_record,
    notice_read::{Budget, Notices},
    pages::{NoticeAudience, Row},
    read_catalog,
};
use crate::{
    chat_cursors::{CursorFile, Mark},
    chat_pending_delivery::{State as DeliveryState, Store as DeliveryStore},
    chat_retired::RetiredSenders,
};
use reverie_contracts::chat_notice::{Cursor, Disposition};
use reverie_core::{chat_delivery::AlertMode, office_access::employee::Caller};
use rusqlite::Connection;
use serde_json::value::RawValue;
use std::{collections::HashMap, io, path::Path};

pub enum NoticeSelection {
    History {
        before: Option<Cursor>,
        stale: bool,
    },
    Bulk {
        cutoff: u64,
        humans: bool,
        before: Option<Cursor>,
    },
}

impl NoticeSelection {
    fn archive(&self) -> bool {
        !matches!(self, Self::Bulk { humans: false, .. })
    }

    fn recent(&self) -> bool {
        matches!(self, Self::Bulk { before: None, .. })
    }

    fn cursor(&self) -> Option<Cursor> {
        match self {
            Self::Bulk { cutoff, before, .. } => before.clone().or_else(|| {
                Some(Cursor {
                    at: *cutoff,
                    id: String::new(),
                })
            }),
            Self::History { before, .. } => before.clone(),
        }
    }
}

pub struct AgentNoticePage {
    room: String,
    caller: Caller,
    preferences: (AlertMode, Vec<u16>),
    prior: Option<Mark>,
    notices: Notices,
    retired: RetiredSenders,
    proof: ChatProof,
    payload: Box<RawValue>,
}

pub fn agent_notices(
    root: &Path,
    caller: Caller,
    room: &str,
    selection: NoticeSelection,
    now: u64,
) -> Result<Option<AgentNoticePage>, Error> {
    let observation = Read {
        prior: seen(root, &caller, room)?,
        notices: Notices::read(root, caller.employee()).map_err(io::Error::other)?,
        retired: RetiredSenders::new(root),
        deliveries: deliveries(root, &caller, room)?,
    };
    let audience = NoticeAudience::read(root, &caller, now)?;
    let preferences = audience.preferences();
    let result = read_catalog(root, None, |db| {
        observation.page(db, &caller, room, &selection, audience)
    })?;
    Ok(result.map(|(payload, proof)| AgentNoticePage {
        room: room.to_owned(),
        caller,
        preferences,
        prior: observation.prior,
        notices: observation.notices,
        retired: observation.retired,
        proof,
        payload,
    }))
}

impl AgentNoticePage {
    pub fn finish(
        self,
        root: &Path,
        now: u64,
        current: impl FnOnce() -> bool,
    ) -> Result<Option<Box<RawValue>>, Error> {
        let audience = NoticeAudience::read(root, &self.caller, now)?;
        let valid = self.proof.current(root)
            && self.notices.current(root)
            && self.retired.current()
            && seen(root, &self.caller, &self.room)? == self.prior
            && audience.preferences() == self.preferences
            && current();
        Ok(valid.then_some(self.payload))
    }
}

struct Read {
    prior: Option<Mark>,
    notices: Notices,
    retired: RetiredSenders,
    deliveries: HashMap<String, DeliveryState>,
}

struct ScanPage<'a> {
    caller: &'a Caller,
    room: &'a AgentRoom,
    selection: &'a NoticeSelection,
    audience: NoticeAudience<'a>,
    read: &'a Read,
}

impl Read {
    fn page(
        &self,
        db: &Connection,
        caller: &Caller,
        room_id: &str,
        selection: &NoticeSelection,
        audience: NoticeAudience<'_>,
    ) -> Result<Option<(Box<RawValue>, ChatProof)>, Error> {
        let Some((_, raw)) = named_record(db, room_id)? else {
            return Ok(None);
        };
        let room: AgentRoom = serde_json::from_str(&raw)?;
        if !room.active() || !room.admits(caller, room_id) {
            return Ok(None);
        }
        let scan = ScanPage {
            caller,
            room: &room,
            selection,
            audience,
            read: self,
        };
        let mut proof = ChatProof::default();
        proof.room(room_id, &raw);
        Ok(Some((scan.project(db, &mut proof)?, proof)))
    }
}

impl ScanPage<'_> {
    fn project(self, db: &Connection, proof: &mut ChatProof) -> Result<Box<RawValue>, Error> {
        let observed = sources::Page::read(db, &self.room.id, self.selection)?;
        let replies = sources::Replies::read(
            &observed,
            self.caller,
            &self.read.retired,
            &self.room.id,
            proof,
        )?;
        let mode = self.audience.preferences().0;
        let unique = self.audience.unique_name(self.room);
        let mut notices = self.read.notices.scan(db, self.audience);
        let mut budget = Budget {
            rows: 1000,
            bytes: 8 * 1024 * 1024,
        };
        let mut entries = Vec::new();
        let coverage = observed.seek_mark(self.read.prior.as_ref());
        for row in &observed.candidates {
            if !notices.audience().allows_joined(row, unique)?
                || sources::mine(row, self.caller, &self.read.retired)?
            {
                continue;
            }
            let source = (&self.room.id, &row.id);
            let digest = crate::chat_notice::source_digest(row.body());
            let evidence = notices.evidence(
                (source.0, source.1),
                row.digest(),
                || digest.clone(),
                proof,
                &mut budget,
            );
            let entry = project::Entry::observe(
                row,
                &replies,
                self.read,
                coverage,
                self.selection,
                evidence,
                digest,
            )?;
            if let Some(entry) = entry {
                proof.message(source.0, source.1, row.digest());
                entries.push(entry);
            }
        }
        project::render(
            self.selection,
            &self.room.id,
            mode,
            entries,
            observed.continuation,
            observed.incomplete || notices.limited(),
        )
    }
}

fn seen(root: &Path, caller: &Caller, room: &str) -> Result<Option<Mark>, Error> {
    Ok(CursorFile::Seen
        .read(root)
        .map_err(io::Error::other)?
        .mark(caller.session(), room)
        .cloned())
}

fn deliveries(
    root: &Path,
    caller: &Caller,
    room: &str,
) -> Result<HashMap<String, DeliveryState>, Error> {
    let mut result = HashMap::new();
    for entry in
        DeliveryStore::pending_for(&root.join("chat-pending-delivery.db"), caller.session())
            .map_err(io::Error::other)?
            .into_iter()
            .filter(|entry| entry.room_id == room)
    {
        let state = result.entry(entry.message_id).or_insert(entry.state);
        if entry.state == DeliveryState::Uncertain {
            *state = entry.state;
        }
    }
    Ok(result)
}
