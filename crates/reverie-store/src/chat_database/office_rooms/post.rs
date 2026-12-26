//! Chat writes share the journal and database of the installed Office.
mod clear;
mod delivery;
mod edit;
mod employee;
mod manage;
mod open;
mod playback;
mod report;
use super::{Audience, Error, MAX_ROW_BYTES, named_record, project};
use crate::{
    chat_archive::{Archive, Week, chat_calendar},
    chat_database::{
        Batch, JournalOutcome, Source, Store,
        journaled::{JournalPlan, JournalRoom},
        recover_archive,
        recovery::message_with_data,
    },
    chat_journal::{field, truthy},
    owner_account::office_identity::primary_timezone,
    private_fs::random_uuid,
};
pub use clear::ClearHistory;
pub use edit::{Change, Edit, EditRequest};
pub(crate) use employee::role_plan_grant;
pub use employee::{EmployeeDraft, EmployeePost};
pub use manage::{RoomChange, RoomManaged, RoomWake, RoomsOrdered};
pub(super) use manage::{StoredRoom, direct, room_identity, room_settings};
pub use open::DirectOpened;
pub use playback::Playback;
pub use report::{ReportFacts, Reportable};
use reverie_contracts::{
    chat_post::{self, PreparedPost},
    js_json::{self, Object, Value},
};
use reverie_core::chat_post::ReplyEvidence;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Draft {
    #[serde(deserialize_with = "message_text")]
    text: Vec<u16>,
    to: Option<Box<RawValue>>,
    reply_to: Option<String>,
    #[serde(skip)]
    poll: Option<Value>,
    /// Uploaded files of the room to attach, by id, as the browser names them.
    #[serde(default, deserialize_with = "attachment_ids")]
    attachments: Vec<String>,
    /// The attachments as the message records them, once found in the room's files.
    #[serde(skip)]
    attached: Vec<Value>,
}

/// A poll as its author asks it. Its question becomes the message text, and the poll rides with the message.
pub struct PollInput<'a> {
    pub question: &'a str,
    pub options: &'a [String],
    pub multi: bool,
    pub closes_at: Option<f64>,
    pub recommended: Option<&'a str>,
    pub to: Option<Box<RawValue>>,
    pub now: i64,
}

impl Draft {
    /// A plain message with the given text, to everyone in its room.
    pub fn note(text: Vec<u16>) -> Self {
        Self {
            text,
            to: None,
            reply_to: None,
            poll: None,
            attachments: Vec::new(),
            attached: Vec::new(),
        }
    }

    /// A poll message, prepared by the shared poll rules. A refusal is returned as the rules wrote it.
    pub fn poll(input: PollInput<'_>) -> Result<Result<Self, Box<RawValue>>, Error> {
        let mut request = Object::default();
        request.set("op", text("createPoll"));
        request.set("question", text(input.question));
        request.set(
            "options",
            Value::Array(input.options.iter().map(|option| text(option)).collect()),
        );
        if input.multi {
            request.set("multi", Value::Bool(true));
        }
        if let Some(closes_at) = input.closes_at {
            request.set("closesAt", Value::Number(closes_at));
        }
        if let Some(recommended) = input.recommended {
            request.set("recommended", text(recommended));
        }
        request.set("now", Value::Number(input.now as f64));
        let response =
            reverie_contracts::chat_message::interaction_command(&encode(&Value::Object(request)))
                .map_err(|error| Error::Refused(error.to_string()))?;
        let Value::Object(mut outcome) = parse(&response)? else {
            return Err(Error::Refused("Invalid chat poll".into()));
        };
        let Some(Value::Object(poll)) = outcome.remove_named("value") else {
            return Ok(Err(RawValue::from_string(response)?));
        };
        let Some(Value::String(question)) = poll.get("question").cloned() else {
            return Err(Error::Refused("Invalid chat poll".into()));
        };
        Ok(Ok(Self {
            text: question,
            to: input.to,
            reply_to: None,
            poll: Some(Value::Object(poll)),
            attachments: Vec::new(),
            attached: Vec::new(),
        }))
    }
}

/// At most ten upload ids, each a UUID as the console's schema requires.
fn attachment_ids<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    let ids = Vec::<String>::deserialize(input)?;
    let uuid = |id: &str| {
        let parts = id.split('-').collect::<Vec<_>>();
        parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12])
            && parts
                .iter()
                .all(|part| part.bytes().all(|byte| byte.is_ascii_hexdigit()))
    };
    if ids.len() > 10 || !ids.iter().all(|id| uuid(id)) {
        return Err(serde::de::Error::custom("Expected at most 10 upload ids"));
    }
    Ok(ids)
}

impl Draft {
    /// Find each named upload among the room's files, once each in the order given. The first id the
    /// room has no file for is returned.
    pub fn attach_files(
        &mut self,
        files: &crate::chat_files::ChatFiles,
        room: &str,
    ) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for id in &self.attachments {
            if !seen.insert(id.as_str()) {
                continue;
            }
            let file = files.find(room, id).ok_or_else(|| id.clone())?;
            self.attached.push(files.attachment(room, &file));
        }
        Ok(())
    }
}

fn message_text<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<u16>, D::Error> {
    let raw = Box::<RawValue>::deserialize(input)?;
    match parse(raw.get()) {
        Ok(Value::String(body)) => Ok(body),
        _ => Err(serde::de::Error::custom("Expected a chat message string")),
    }
}

/// The HTTP authority selects the author. Message bodies carry no identity fields.
pub struct Author<'a> {
    pub id: &'a str,
    pub name: &'a [u16],
    pub owner: bool,
}

pub enum Post {
    Saved(Box<RawValue>),
    Missing,
    Invalid(Box<RawValue>),
    Refused,
    Held,
}

pub struct LiveChat {
    root: PathBuf,
    archive: Archive,
    recovered: Option<Source>,
    pending: Option<crate::chat_pending_delivery::Store>,
}

impl LiveChat {
    pub fn new(root: PathBuf) -> Self {
        Self {
            archive: Archive::new(root.join("chat-archive")),
            root,
            recovered: None,
            pending: None,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn append<G>(
        &mut self,
        id: &str,
        draft: Draft,
        author: Author<'_>,
        at: i64,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<Post, Error> {
        let Some(mut database) = self.open()? else {
            return Ok(Post::Missing);
        };
        let audience = if author.owner && author.id == "owner" {
            Audience::PrimaryOwner
        } else {
            Audience::Shared
        };
        let Some(room) = RoomSnapshot::read(&database.db, id, draft.reply_to.as_deref(), audience)?
        else {
            return Ok(Post::Missing);
        };
        let mut message = match room.prepare(id, draft, author, at)? {
            Prepared::Message(message) => message,
            Prepared::Invalid(error) => return Ok(Post::Invalid(error)),
        };
        let destinations = delivery::plan(
            &self.root,
            &serde_json::from_str(&room.data)?,
            &mut message,
            room.reply.as_deref(),
        )?;
        let batch = message.batch(id)?;
        let outcome = self.commit_mutation(
            &mut database,
            Mutation {
                id: &room.id,
                name: &room.name,
                batch: &batch,
                at,
                deliveries: &destinations,
            },
            admit,
            |db, root, authority| Ok(room.still_current(db)? && current(root, authority)),
        )?;
        Ok(match outcome {
            JournalOutcome::Committed => Post::Saved(message.raw),
            JournalOutcome::Rejected { .. } => Post::Refused,
            JournalOutcome::Held { .. } => Post::Held,
        })
    }

    fn open(&self) -> Result<Option<Store>, Error> {
        let file = self.root.join("chat.db");
        match fs::symlink_metadata(&file) {
            Ok(metadata) if metadata.is_file() => Store::open_installed(&file).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                super::before_import(&self.root)?;
                Ok(None)
            }
            Err(error) => Err(error.into()),
            Ok(_) => Err(Error::Replaced),
        }
    }

    fn commit_mutation<G>(
        &mut self,
        database: &mut Store,
        mutation: Mutation<'_>,
        admit: impl FnOnce(&Path) -> Option<G>,
        confirm: impl FnOnce(&Connection, &Path, &G) -> Result<bool, Error>,
    ) -> Result<JournalOutcome, Error> {
        let rooms = [(mutation.id, mutation.name)];
        let transaction = Transaction {
            rooms: &rooms,
            batch: mutation.batch,
            at: mutation.at,
            deliveries: mutation.deliveries,
        };
        self.commit_transaction(database, transaction, admit, confirm)
    }

    /// Journal and commit one batch that may change several rooms.
    fn commit_transaction<G>(
        &mut self,
        database: &mut Store,
        mutation: Transaction<'_>,
        admit: impl FnOnce(&Path) -> Option<G>,
        confirm: impl FnOnce(&Connection, &Path, &G) -> Result<bool, Error>,
    ) -> Result<JournalOutcome, Error> {
        let zone = primary_timezone(&self.root).map_err(io::Error::other)?;
        let week = chat_calendar(mutation.at, &zone)
            .map_err(io::Error::other)?
            .week;
        self.recover(database.history_source(), &week, mutation.at)?;
        let plan = mutation.plan(week);
        let mut delivery = delivery::Publication::new(self.pending.take(), mutation.deliveries);
        let outcome = database.commit_journaled_checked(
            &self.archive,
            mutation.batch,
            &plan,
            || admit(&self.root).ok_or_else(|| Error::Refused("Chat authority changed".into())),
            |db, authority| {
                delivery.stage(&self.root, db)?;
                if confirm(db, &self.root, authority)? {
                    Ok(())
                } else {
                    Err(Error::Refused(
                        "Chat room or writing authority changed".into(),
                    ))
                }
            },
        );
        self.pending = delivery.finish(&outcome);
        outcome
    }

    fn recover(&mut self, source: &Source, week: &str, at: i64) -> Result<(), Error> {
        if self.recovered.as_ref() != Some(source) || self.archive.recovery_pending() {
            recover_archive(source, &self.archive, &Week::parse(week)?, at as f64)?;
            self.recovered = Some(source.clone());
        }
        Ok(())
    }
}

#[derive(PartialEq)]
struct RoomSnapshot {
    id: String,
    audience: Audience,
    data: String,
    name: Vec<u16>,
    latest: Option<(String, f64)>,
    target: Option<String>,
    reply: Option<String>,
    members: Vec<String>,
    participants: Option<Vec<String>>,
    after: f64,
}

impl RoomSnapshot {
    fn read(
        db: &Connection,
        id: &str,
        target: Option<&str>,
        audience: Audience,
    ) -> Result<Option<Self>, Error> {
        let Some((_, data)) = named_record(db, id)? else {
            return Ok(None);
        };
        let Some(room) = project(id, &data, audience)? else {
            return Ok(None);
        };
        let latest = latest_message(db, id)?;
        let reply = target
            .filter(|id| !id.is_empty())
            .map(|target| reply_row(db, id, target, room.after()))
            .transpose()?
            .flatten();
        let members = room
            .members()?
            .into_iter()
            .map(|member| member.session_id)
            .collect();
        let after = room.after();
        Ok(Some(Self {
            id: id.to_owned(),
            audience,
            data,
            name: room.stored_name,
            latest,
            target: target.map(str::to_owned),
            reply,
            members,
            participants: room.direct.map(|dm| dm.participants),
            after,
        }))
    }

    fn still_current(&self, db: &Connection) -> Result<bool, Error> {
        Ok(Self::read(db, &self.id, self.target.as_deref(), self.audience)?.as_ref() == Some(self))
    }

    fn prepare(
        &self,
        id: &str,
        draft: Draft,
        author: Author<'_>,
        at: i64,
    ) -> Result<Prepared, Error> {
        let room = compose_room(
            id,
            &self.members,
            self.participants.as_deref(),
            self.latest.as_ref(),
        );
        let mut reply = self
            .reply
            .as_deref()
            .map(|raw| reply_evidence(raw, id, self.target.as_deref()))
            .transpose()?;
        let (wire, body) = draft.plan(room, human_sender(author), &[], at)?;
        compose_message(&wire, &body, |_| Ok(reply.take()))
    }
}

fn compose_room(
    id: &str,
    members: &[String],
    participants: Option<&[String]>,
    latest: Option<&(String, f64)>,
) -> Object {
    let mut room = Object::default();
    room.set("id", text(id));
    room.set("archived", Value::Bool(false));
    room.set(
        "members",
        Value::Array(members.iter().map(|member| text(member)).collect()),
    );
    if let Some(participants) = participants {
        room.set(
            "participants",
            Value::Array(participants.iter().map(|id| text(id)).collect()),
        );
    }
    if let Some((_, at)) = latest {
        room.set("lastAt", Value::Number(*at));
    }
    room
}

fn compose_message(
    wire: &str,
    body: &[u16],
    observe: impl FnMut(&[u16]) -> Result<Option<ReplyEvidence>, Error>,
) -> Result<Prepared, Error> {
    match chat_post::compose(wire, body, observe, || {
        random_uuid().map_err(io::Error::other).map_err(Error::from)
    }) {
        Ok(PreparedPost::Message { envelope, text }) => prepared_message(&envelope, text),
        Ok(PreparedPost::Refused(error)) => Ok(Prepared::Invalid(RawValue::from_string(error)?)),
        Err(chat_post::Error::Wire(_)) => invalid("Invalid chat message or recipients"),
        Err(chat_post::Error::Effect(error)) => Err(error),
    }
}

struct Mutation<'a> {
    id: &'a str,
    name: &'a [u16],
    batch: &'a Batch,
    at: i64,
    deliveries: &'a [crate::chat_pending_delivery::Receipt],
}

/// The rooms named by one journaled batch, with the names its archive lines carry.
struct Transaction<'a> {
    rooms: &'a [(&'a str, &'a [u16])],
    batch: &'a Batch,
    at: i64,
    deliveries: &'a [crate::chat_pending_delivery::Receipt],
}

impl Transaction<'_> {
    fn plan(&self, week: String) -> JournalPlan {
        JournalPlan {
            at: self.at as f64,
            default_week: week.clone(),
            rooms: self
                .rooms
                .iter()
                .map(|(id, name)| JournalRoom {
                    id: (*id).to_owned(),
                    week: week.clone(),
                    name: name.to_vec(),
                })
                .collect(),
        }
    }
}

fn human_sender(author: Author<'_>) -> Object {
    let mut sender = Object::default();
    sender.set("kind", text(if author.owner { "user" } else { "human" }));
    sender.set("name", Value::String(author.name.to_vec()));
    sender.set("humanId", text(author.id));
    if author.owner {
        sender.set("mark", text("owner_typed"));
    } else {
        sender.set("access", text("limited"));
    }
    sender
}

impl Draft {
    fn plan(
        self,
        room: Object,
        sender: Object,
        also_answers: &[String],
        at: i64,
    ) -> Result<(String, Vec<u16>), Error> {
        let mut extra = Object::default();
        if let Some(reply) = self.reply_to {
            extra.set("replyTo", text(&reply));
        }
        if let Some(poll) = self.poll {
            extra.set("poll", poll);
        }
        if !self.attached.is_empty() {
            extra.set("attachments", Value::Array(self.attached));
        }
        if !also_answers.is_empty() {
            extra.set(
                "alsoAnswers",
                Value::Array(also_answers.iter().map(|id| text(id)).collect()),
            );
        }
        let mut wire = Object::default();
        wire.set("room", Value::Object(room));
        wire.set("from", Value::Object(sender));
        wire.set("extra", Value::Object(extra));
        wire.set("now", Value::Number(at as f64));
        let to = self
            .to
            .map_or_else(|| Ok(text("all")), |raw| parse(raw.get()))?;
        wire.set("to", to);
        Ok((encode(&Value::Object(wire)), self.text))
    }
}

enum Prepared {
    Message(Message),
    Invalid(Box<RawValue>),
}

struct Message {
    value: Value,
    raw: Box<RawValue>,
}

impl Message {
    fn batch(&self, room: &str) -> Result<Batch, Error> {
        Ok(Batch {
            rooms: vec![],
            messages: vec![message_with_data(
                room,
                &self.value,
                if field(&self.value, "phoneWakes").is_some() {
                    encode(&self.value)
                } else {
                    self.raw.get().to_owned()
                },
            )?],
            deleted_rooms: vec![],
            txn: None,
        })
    }

    fn arm_phones(&mut self, recipients: Vec<Value>) {
        if let Value::Object(row) = &mut self.value {
            row.set("phoneWakes", Value::Array(recipients));
        }
    }
}

fn prepared_message(envelope: &str, text: Vec<u16>) -> Result<Prepared, Error> {
    let Value::Object(mut payload) = parse(envelope)? else {
        return Err(Error::Refused("Invalid chat envelope".into()));
    };
    let Some(Value::Object(mut row)) = payload.remove_named("message") else {
        return Err(Error::Refused("Missing chat message".into()));
    };
    row.set("text", Value::String(text));
    let value = Value::Object(row);
    let raw = RawValue::from_string(encode(&value))?;
    Ok(Prepared::Message(Message { value, raw }))
}

/// The newest committed message of a room. A new message is timed after it.
fn latest_message(db: &Connection, room: &str) -> Result<Option<(String, f64)>, Error> {
    Ok(db
        .prepare_cached(
            "SELECT id, at FROM messages WHERE room_id = ? ORDER BY at DESC, id DESC LIMIT 1",
        )?
        .query_row([room], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

fn reply_row(
    db: &Connection,
    room: &str,
    target: &str,
    after: f64,
) -> Result<Option<String>, Error> {
    let raw: Option<Option<String>> = db.prepare_cached(
        "SELECT CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END FROM messages WHERE room_id = ?2 AND id = ?3 AND at > ?4"
    )?.query_row(params![MAX_ROW_BYTES, room, target, after], |row| row.get(0)).optional()?;
    raw.map(|value| value.ok_or(Error::Limit("Office message metadata is too large")))
        .transpose()
}

fn reply_evidence(raw: &str, room: &str, target: Option<&str>) -> Result<ReplyEvidence, Error> {
    let value = parse(raw)?;
    let target = target.ok_or(Error::Limit("Missing reply target"))?;
    let id: Vec<u16> = target.encode_utf16().collect();
    let room_id: Vec<u16> = room.encode_utf16().collect();
    if field(&value, "id") != Some(&Value::String(id.clone()))
        || field(&value, "roomId") != Some(&Value::String(room_id.clone()))
    {
        return Err(Error::Refused("Reply row does not match its key".into()));
    }
    Ok(ReplyEvidence {
        id,
        room_id,
        deleted: truthy(field(&value, "deleted")),
    })
}

fn parse(raw: &str) -> Result<Value, Error> {
    js_json::parse(raw, 32).map_err(|_| Error::Refused("Invalid Office chat JSON".into()))
}

pub(super) fn encode(value: &Value) -> String {
    let mut raw = String::new();
    js_json::stringify(value, &mut raw);
    raw
}

pub(super) fn text(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

fn invalid(reason: &str) -> Result<Prepared, Error> {
    Ok(Prepared::Invalid(serde_json::value::to_raw_value(
        &serde_json::json!({"code":"INVALID_INPUT","error":reason}),
    )?))
}
