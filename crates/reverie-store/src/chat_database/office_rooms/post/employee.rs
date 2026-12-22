//! Boxed employee posts use the same journaled writer as browser posts.
mod permission;
mod projection;

use super::super::agent_messages::AgentRoom;
use super::delivery;
use super::{
    Draft, Error, JournalOutcome, LiveChat, Mutation, Object, Prepared, RawValue, Value,
    compose_message, compose_room, message_text, named_record, parse, reply_evidence, reply_row,
    text,
};
use crate::{
    chat_cursors::{CursorFile, Mark},
    owner_account::office_identity::{primary_agent_name, primary_timezone},
};
use permission::{Override, Roles};
use reverie_core::{
    chat_message::MAX_MESSAGE_UNITS, chat_post::MAX_REPLY_TARGETS, ids::ChatMessageId,
    office_access::employee::Caller,
};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::value::to_raw_value;
use std::{collections::BTreeMap, io, path::Path};

pub(crate) fn role_plan_grant(root: &Path, employee: &str) -> Result<bool, Error> {
    Roles::read(root).map(|roles| roles.plans_view_all(employee))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EmployeeDraft {
    #[serde(deserialize_with = "message_text")]
    text: Vec<u16>,
    to: Option<Vec<String>>,
    reply_to: Option<String>,
    also_answers: Option<Vec<String>>,
    if_no_newer_than: Option<String>,
    if_latest: Option<bool>,
    attachments: Option<Vec<String>>,
    #[serde(rename = "requireAgent")]
    _require_agent: Option<bool>,
    #[serde(rename = "spoken")]
    _spoken: Option<bool>,
}

impl EmployeeDraft {
    pub fn valid(&self) -> bool {
        let valid_id = |id: &str| ChatMessageId::parse(id).is_ok();
        self.text.len() <= MAX_MESSAGE_UNITS
            && self.attachments.as_ref().is_none_or(Vec::is_empty)
            && self.reply_to.as_deref().is_none_or(valid_id)
            && self.if_no_newer_than.as_deref().is_none_or(valid_id)
            && self.also_answers.as_ref().is_none_or(|ids| {
                self.reply_to.is_some()
                    && (1..MAX_REPLY_TARGETS).contains(&ids.len())
                    && ids.iter().all(|id| valid_id(id))
            })
            && self.if_latest != Some(false)
            && !(self.if_latest.is_some() && self.if_no_newer_than.is_some())
            && self.to.as_ref().is_none_or(|tokens| {
                tokens.len() <= 50
                    && tokens
                        .iter()
                        .all(|token| (1..=100).contains(&token.trim().encode_utf16().count()))
            })
    }

    fn cursor<'a>(&'a self, seen: Option<&'a Mark>) -> Option<&'a str> {
        if self.if_latest == Some(true) {
            seen.map(|mark| mark.message_id.as_str())
        } else {
            self.if_no_newer_than.as_deref()
        }
    }

    fn guarded(&self) -> bool {
        self.if_latest.is_some() || self.if_no_newer_than.is_some()
    }
}

pub enum EmployeePost {
    Saved(Box<RawValue>),
    Invalid(Box<RawValue>),
    Crossed(Box<RawValue>),
    Missing,
    Forbidden,
    Refused,
    Held,
}

#[derive(Deserialize)]
struct Metadata {
    name: Box<RawValue>,
    #[serde(default)]
    overrides: Vec<Override>,
}

struct Snapshot {
    data: String,
    room: AgentRoom,
    name: Vec<u16>,
    latest: Option<(String, f64)>,
    replies: BTreeMap<String, Option<String>>,
}

impl Snapshot {
    fn read(
        db: &Connection,
        id: &str,
        caller: &Caller,
        draft: &EmployeeDraft,
    ) -> Result<Option<(Self, Vec<Override>)>, Error> {
        let Some((_, data)) = named_record(db, id)? else {
            return Ok(None);
        };
        let room: AgentRoom = serde_json::from_str(&data)?;
        if !room.active() || !room.admits(caller, id) {
            return Ok(None);
        }
        let fields: Metadata = serde_json::from_str(&data)?;
        let Value::String(name) = parse(fields.name.get())? else {
            return Err(Error::Refused("Invalid chat room name".into()));
        };
        let ids = draft
            .reply_to
            .iter()
            .chain(draft.also_answers.iter().flatten());
        let replies = ids
            .map(|target| {
                Ok((
                    target.clone(),
                    reply_row(db, id, target, f64::NEG_INFINITY)?,
                ))
            })
            .collect::<Result<_, Error>>()?;
        Ok(Some((
            Self {
                data,
                room,
                name,
                latest: latest_message(db, id)?,
                replies,
            },
            fields.overrides,
        )))
    }

    fn current(&self, db: &Connection) -> Result<bool, Error> {
        let id = &self.room.id;
        if named_record(db, id)?.is_none_or(|(_, raw)| raw != self.data)
            || latest_message(db, id)? != self.latest
        {
            return Ok(false);
        }
        for (target, observed) in &self.replies {
            if &reply_row(db, id, target, f64::NEG_INFINITY)? != observed {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn compose(
        &self,
        caller: &Caller,
        name: &[u16],
        draft: EmployeeDraft,
        to: Option<Box<RawValue>>,
        at: i64,
    ) -> Result<Prepared, Error> {
        let mut sender = Object::default();
        sender.set("kind", text("agent"));
        sender.set("sessionId", text(caller.session()));
        sender.set("employeeId", text(caller.employee()));
        sender.set("name", Value::String(name.to_vec()));
        let members = self
            .room
            .members
            .iter()
            .map(|member| member.session_id.clone())
            .collect::<Vec<_>>();
        let room = compose_room(
            &self.room.id,
            &members,
            self.room.participants(),
            self.latest.as_ref(),
        );
        let plan = Draft {
            text: draft.text,
            to,
            reply_to: draft.reply_to,
            poll: None,
            attachments: Vec::new(),
            attached: Vec::new(),
        };
        let (wire, body) = plan.plan(
            room,
            sender,
            draft.also_answers.as_deref().unwrap_or_default(),
            at,
        )?;
        compose_message(&wire, &body, |target| {
            let id = String::from_utf16(target).map_err(io::Error::other)?;
            self.replies
                .get(&id)
                .and_then(Option::as_deref)
                .map(|raw| reply_evidence(raw, &self.room.id, Some(&id)))
                .transpose()
        })
    }
}

struct Context<'a> {
    caller: &'a Caller,
    id: &'a str,
}

impl LiveChat {
    pub fn append_employee(
        &mut self,
        id: &str,
        caller: &Caller,
        draft: EmployeeDraft,
        at: i64,
        current: impl Fn() -> bool,
    ) -> Result<EmployeePost, Error> {
        let scope = Context { caller, id };
        let Some(mut database) = self.open()? else {
            return Ok(EmployeePost::Missing);
        };
        let Some((room, overrides)) = Snapshot::read(&database.db, id, caller, &draft)? else {
            return Ok(EmployeePost::Missing);
        };
        let roles = Roles::read(&self.root)?;
        let lead = room.room.members.iter().any(|member| {
            member.session_id == caller.session() && member.role.as_deref() == Some("coordinator")
        });
        if !roles.allows(caller, lead, &overrides) {
            return Ok(EmployeePost::Forbidden);
        }
        let Some(mut observed) =
            projection::PostRead::prepare(&self.root, &database.db, &scope, &room, &draft)?
        else {
            return Ok(EmployeePost::Invalid(to_raw_value(&serde_json::json!({
                "code":"INVALID_INPUT", "error":"Unknown or ambiguous chat recipient"
            }))?));
        };
        if let Some(crossed) = observed.crossed.take() {
            return Ok(EmployeePost::Crossed(crossed));
        }
        let prepared = room.compose(
            caller,
            &posted_name(&self.root, caller)?,
            draft,
            observed.to.take(),
            at,
        )?;
        let mut message = match prepared {
            Prepared::Message(message) => message,
            Prepared::Invalid(wire) => return Ok(EmployeePost::Invalid(wire)),
        };
        let reply = primary_reply(&room, &message);
        let destinations = delivery::plan(&self.root, &room.room, &mut message, reply)?;
        let batch = message.batch(id)?;
        let outcome = self.commit_mutation(
            &mut database,
            Mutation {
                id,
                name: &room.name,
                batch: &batch,
                at,
                deliveries: &destinations,
            },
            |root| (current() && roles.current(root).unwrap_or(false)).then_some(()),
            |db, root, ()| {
                Ok(current()
                    && room.current(db)?
                    && observed.current(db, root, &scope)?
                    && roles.current(root)?)
            },
        )?;
        match outcome {
            JournalOutcome::Committed => observed.saved(message.raw),
            JournalOutcome::Rejected { .. } => Ok(EmployeePost::Refused),
            JournalOutcome::Held { .. } => Ok(EmployeePost::Held),
        }
    }
}

fn primary_reply<'a>(room: &'a Snapshot, message: &super::Message) -> Option<&'a str> {
    let Some(Value::String(id)) = super::field(&message.value, "replyTo") else {
        return None;
    };
    room.replies.get(&String::from_utf16(id).ok()?)?.as_deref()
}

fn posted_name(root: &Path, caller: &Caller) -> Result<Vec<u16>, Error> {
    Ok(
        primary_agent_name(root, caller.employee(), caller.session())
            .map_err(io::Error::other)?
            .unwrap_or_else(|| caller.session().encode_utf16().take(8).collect()),
    )
}

fn latest_message(db: &Connection, room: &str) -> Result<Option<(String, f64)>, Error> {
    Ok(db
        .prepare_cached(
            "SELECT id, at FROM messages WHERE room_id = ? ORDER BY at DESC, id DESC LIMIT 1",
        )?
        .query_row([room], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

fn seen(root: &Path, scope: &Context<'_>) -> Result<Option<Mark>, Error> {
    Ok(CursorFile::Seen
        .read(root)
        .map_err(io::Error::other)?
        .mark(scope.caller.session(), scope.id)
        .cloned())
}
