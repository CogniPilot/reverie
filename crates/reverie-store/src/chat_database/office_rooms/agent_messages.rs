//! Exact journal citations from a committed room snapshot.
use super::{
    ChatProof, Error, Source, catalog, check_version, named_record,
    proof::{revision, selected_message},
    read_catalog,
};
use reverie_contracts::js_json;
use reverie_core::{chat_delivery, office_access::employee::Caller};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{path::Path, time::Duration};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentRoom {
    pub(super) id: String,
    pub(super) name: Option<Box<RawValue>>,
    owner: Option<String>,
    archived_at: Option<f64>,
    kind: Option<String>,
    dm: Option<Vec<String>>,
    pub(super) wake: Option<String>,
    #[serde(default)]
    pub(super) members: Vec<Member>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Member {
    pub(super) session_id: String,
    pub(super) last_name: Option<Box<RawValue>>,
    pub(super) role: Option<String>,
    pub(super) notify: Option<String>,
    pub(super) voice: Option<bool>,
    pub(super) post_only: Option<bool>,
}

impl AgentRoom {
    pub(super) fn receives_pane_chat(&self, session: &str) -> bool {
        self.pane_members()
            .any(|member| member.session_id == session)
    }

    pub(super) fn pane_members(&self) -> impl Iterator<Item = &Member> {
        let visible = self.owner.is_none() && self.active();
        let participants = self.participants();
        self.members.iter().filter(move |member| {
            visible
                && member.session_id != "user"
                && member.post_only != Some(true)
                && (!self.is_dm()
                    || participants
                        .is_some_and(|ids| ids.len() >= 2 && ids.contains(&member.session_id)))
        })
    }

    pub(super) fn unique_name(&self, caller: &Caller, name: &[u16]) -> bool {
        self.unique_session_name(caller.session(), name)
    }

    pub(super) fn unique_session_name(&self, session: &str, name: &[u16]) -> bool {
        let names: Vec<_> = self
            .members
            .iter()
            .map(|member| {
                if member.session_id == session {
                    return name.to_vec();
                }
                let stored = member.last_name.as_deref().and_then(|raw| {
                    match js_json::parse(raw.get(), 1).ok()? {
                        js_json::Value::String(name) if !name.is_empty() => Some(name),
                        _ => None,
                    }
                });
                stored.unwrap_or_else(|| member.session_id.encode_utf16().take(8).collect())
            })
            .collect();
        chat_delivery::unique_name(names.iter().map(Vec::as_slice), name)
    }

    pub(super) fn active(&self) -> bool {
        self.archived_at.is_none_or(|at| at == 0.)
    }

    pub(super) fn is_dm(&self) -> bool {
        self.kind.as_deref() == Some("dm")
    }

    pub(super) fn participants(&self) -> Option<&[String]> {
        self.dm.as_deref().filter(|_| self.is_dm())
    }

    pub(super) fn admits(&self, caller: &Caller, id: &str) -> bool {
        self.id == id
            && self.owner.as_deref() == caller.owner()
            && self
                .members
                .iter()
                .any(|member| member.session_id == caller.session())
            && (!self.is_dm()
                || self.dm.as_ref().is_some_and(|ids| {
                    ids.len() >= 2 && ids.iter().any(|id| id == caller.session())
                }))
    }
}

pub(crate) struct AgentMessages<'a> {
    caller: &'a Caller,
    db: Option<&'a Connection>,
    proof: ChatProof,
}

impl AgentMessages<'_> {
    pub(crate) fn observe<T>(
        root: &Path,
        caller: &Caller,
        mut read: impl FnMut(&mut AgentMessages<'_>) -> T,
    ) -> (T, ChatProof) {
        let observed = read_catalog(root, None, |db| {
            Ok(Some(visit(caller, Some(db), &mut read)))
        });
        observed
            .ok()
            .flatten()
            .unwrap_or_else(|| visit(caller, None, &mut read))
    }

    pub(crate) fn visible(&mut self, room: &str, id: &str) -> Option<String> {
        let citation = checked_message(self.db?, self.caller, room, id).ok()??;
        self.proof.room(room, &citation.metadata);
        self.proof.message(room, id, revision(&citation.raw));
        Some(citation.projected)
    }
}

/// Hold the installed chat write reservation until the journal transaction returns.
pub(crate) struct AgentChatWrite<'a> {
    root: &'a Path,
    caller: &'a Caller,
    locked: Option<LockedChat>,
}

pub(crate) struct LockedChat {
    source: Source,
    pub(crate) db: Connection,
}

impl<'a> AgentChatWrite<'a> {
    pub(crate) fn open(root: &'a Path, caller: &'a Caller) -> Result<Self, Error> {
        let locked = LockedChat::at(root, Duration::from_millis(250))?;
        Ok(Self {
            root,
            caller,
            locked,
        })
    }

    pub(crate) fn current(&self) -> bool {
        match &self.locked {
            Some(lock) => lock.current().is_ok(),
            None => catalog(self.root).is_ok_and(|source| source.is_none()),
        }
    }

    pub(super) fn covers(&self, proof: &ChatProof) -> Result<bool, Error> {
        match &self.locked {
            Some(lock) => proof.verify(&lock.db),
            None => Ok(false),
        }
    }

    pub(crate) fn visible(&self, room: &str, id: &str) -> Result<Option<String>, Error> {
        let Some(lock) = &self.locked else {
            return Ok(None);
        };
        Ok(checked_message(&lock.db, self.caller, room, id)?.map(|citation| citation.projected))
    }
}

impl LockedChat {
    pub(crate) fn at(root: &Path, wait: Duration) -> Result<Option<Self>, Error> {
        catalog(root)?
            .map(|source| Self::open(source, wait))
            .transpose()
    }

    pub(crate) fn current(&self) -> Result<(), Error> {
        Ok(self.source.check_connection(&self.db)?)
    }

    fn open(source: Source, wait: Duration) -> Result<Self, Error> {
        let db = Connection::open_with_flags(
            &source.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(wait)?;
        db.pragma_update(None, "trusted_schema", "OFF")?;
        // This transaction only fences other writers. Closing the connection releases it.
        db.execute_batch("BEGIN IMMEDIATE")?;
        source.check_connection(&db)?;
        check_version(&db, &source.path)?;
        Ok(Self { source, db })
    }
}

struct CitationRow {
    metadata: String,
    raw: String,
    projected: String,
}

fn checked_message(
    db: &Connection,
    caller: &Caller,
    room: &str,
    id: &str,
) -> Result<Option<CitationRow>, Error> {
    let Some((_, metadata)) = named_record(db, room)? else {
        return Ok(None);
    };
    let record: AgentRoom = serde_json::from_str(&metadata).map_err(|_| malformed())?;
    if !record.admits(caller, room) {
        return Ok(None);
    }
    let Some(raw) = selected_message(db, room, id)? else {
        return Ok(None);
    };
    let row: VisibleRow<'_> = serde_json::from_str(&raw).map_err(|_| malformed())?;
    if !row.matches(room, id)? {
        return Ok(None);
    }
    let projected = serde_json::to_string(&row).map_err(|_| malformed())?;
    Ok(Some(CitationRow {
        metadata,
        raw,
        projected,
    }))
}

fn visit<T>(
    caller: &Caller,
    db: Option<&Connection>,
    read: &mut impl FnMut(&mut AgentMessages<'_>) -> T,
) -> (T, ChatProof) {
    let mut messages = AgentMessages {
        caller,
        db,
        proof: ChatProof::default(),
    };
    let result = read(&mut messages);
    (result, messages.proof)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct VisibleRow<'a> {
    id: String,
    room_id: String,
    at: f64,
    #[serde(borrow)]
    text: &'a RawValue,
    #[serde(borrow)]
    from: &'a RawValue,
    #[serde(borrow, skip_serializing)]
    deleted: Option<&'a RawValue>,
}

impl VisibleRow<'_> {
    fn matches(&self, room: &str, id: &str) -> Result<bool, Error> {
        if self.room_id != room || self.id != id {
            return Ok(false);
        }
        let deleted = self
            .deleted
            .map(|field| js_json::parse(field.get(), 32))
            .transpose()
            .map_err(|_| malformed())?;
        Ok(!crate::chat_journal::truthy(deleted.as_ref()))
    }
}

fn malformed() -> Error {
    Error::Refused("The journal citation data is malformed".into())
}
