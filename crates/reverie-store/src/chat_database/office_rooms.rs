//! Human-facing channels and personal conversations from the installed database.
mod agent_messages;
mod attachments;
mod attention;
mod console;
mod delivery;
mod direct;
mod history;
mod hook_notes;
mod hook_summary;
mod notice_pages;
mod notice_read;
mod pages;
mod post;
mod proof;
mod rules;
mod startup;
mod wake;
use super::{Error, Source, check_version};
use crate::phone_modes as phone;
pub(crate) use agent_messages::LockedChat;
pub(crate) use agent_messages::{AgentChatWrite, AgentMessages};
pub use attachments::{AttachmentReferences, attachment_references, room_present};
pub(crate) use attention::{board_coordinator, board_poll, board_rooms};
pub use console::{
    ConsoleDirectory, ConsoleHistory, ConsoleMoment, ConsoleWindow, HistoryPage, console_history,
    console_room, console_rooms,
};
pub use delivery::{AgentDeliveryStatus, agent_delivery_status};
pub(crate) use delivery::{committed_deliveries, retain_committed_deliveries};
use direct::Direct;
pub use history::{History, Member, Message, history};
pub use hook_notes::{PlaybackFacts, PlaybackOutcome, PlaybackReason};
pub use hook_summary::{AgentHookSummary, agent_hook_summary};
pub use notice_pages::{AgentNoticePage, NoticeSelection, agent_notices};
pub use pages::{
    AgentDirectory, AgentExactMessage, AgentPage, NoticeAction, NoticeOutcome, OfficeSearch,
    PageSelection, Pins, Presentation, agent_directory, agent_exact_message, agent_page,
    employee_pins, new_exact_read_token, office_pins, office_search,
};
pub(crate) use post::role_plan_grant;
pub use post::{
    Author, Change, ClearHistory, DirectOpened, Draft, Edit, EditRequest, LiveChat, Playback,
    PollInput, Post, ReportFacts, Reportable,
};
pub use post::{EmployeeDraft, EmployeePost};
pub use post::{RoomChange, RoomManaged, RoomWake, RoomsOrdered};
pub(crate) use proof::ChatProof;
use reverie_contracts::js_json::{self, Value};
pub(crate) use rules::RulesHint;
pub use rules::RulesObservation;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
pub(crate) use startup::startup_unread;
use std::{collections::HashSet, fs, io, path::Path};
pub use wake::NativeWakeBatch;

const MAX_ROW_BYTES: i64 = 1024 * 1024;
const MAX_CATALOG_BYTES: usize = 64 * 1024 * 1024;

#[derive(Serialize)]
pub struct Room {
    pub id: String,
    pub name: Box<RawValue>,
    pub topic: Box<RawValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Dm,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Audience {
    Shared,
    PrimaryOwner,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: String,
    name: Box<RawValue>,
    topic: Option<Box<RawValue>>,
    created_at: f64,
    archived_at: Option<f64>,
    kind: Option<String>,
    dm: Option<Box<RawValue>>,
    members: Option<Box<RawValue>>,
    owner_history_after: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    owner: bool,
}

fn present<'de, D: serde::Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(de).map(|_| true)
}

pub fn list(root: &Path) -> Result<Vec<Room>, Error> {
    read_catalog(root, Vec::new(), |db| read_rooms(db, Audience::Shared))
}

pub fn list_for_primary_owner(root: &Path) -> Result<Vec<Room>, Error> {
    read_catalog(root, Vec::new(), |db| {
        read_rooms(db, Audience::PrimaryOwner)
    })
}

/// The current coordinator seats of the primary Office's shared rooms.
pub fn plan_coordinators(root: &Path) -> Result<HashSet<String>, Error> {
    read_catalog(root, HashSet::new(), |db| {
        let mut sessions = HashSet::new();
        visit_rooms(db, |id, _, raw| {
            let Some(members) = project(id, raw, Audience::Shared)?.and_then(|room| room.members)
            else {
                return Ok(());
            };
            sessions.extend(coordinator_members(&members)?);
            Ok(())
        })?;
        Ok(sessions)
    })
}

fn coordinator_members(raw: &RawValue) -> Result<impl Iterator<Item = String>, Error> {
    let members: Vec<PlanMember> = serde_json::from_str(raw.get())?;
    Ok(members.into_iter().filter_map(|member| {
        (member.role.as_deref() == Some("coordinator")).then_some(member.session_id)
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanMember {
    session_id: String,
    role: Option<String>,
}

pub fn all_current(root: &Path, ids: &HashSet<String>) -> Result<bool, Error> {
    Ok(selected(root, ids)?.len() == ids.len())
}

/// Read only rooms named in a bounded grant list. Unrelated room rows are never opened.
pub fn selected(root: &Path, ids: &HashSet<String>) -> Result<Vec<Room>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() > 50 {
        return Err(Error::Limit(
            "Office room grants are limited to fifty rooms",
        ));
    }
    read_catalog(root, Vec::new(), |db| read_selected(db, ids))
}

fn read_catalog<T>(
    root: &Path,
    empty: T,
    read: impl FnOnce(&Connection) -> Result<T, Error>,
) -> Result<T, Error> {
    let Some(source) = catalog(root)? else {
        return Ok(empty);
    };
    source.read_snapshot(|snapshot| {
        let db = snapshot.connection();
        check_version(db, &source.path)?;
        read(db)
    })
}

fn catalog(root: &Path) -> Result<Option<Source>, Error> {
    let path = root.join("chat.db");
    match fs::symlink_metadata(&path) {
        Ok(file) if file.is_file() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return before_import(root).map(|()| None);
        }
        _ => return Err(Error::Replaced),
    }
    let source = Source::select(&path)?;
    if source.path != path {
        return Err(Error::Replaced);
    }
    Ok(Some(source))
}

fn before_import(root: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(root.join("chatrooms.json")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err(Error::Refused(
            "The Office chat database has not been imported".into(),
        )),
    }
}

fn read_selected(db: &Connection, ids: &HashSet<String>) -> Result<Vec<Room>, Error> {
    let rows = ids
        .iter()
        .map(|id| named(db, id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(order_rooms(rows.into_iter().flatten().collect()))
}

fn named(db: &Connection, id: &str) -> Result<Option<(f64, i64, Room)>, Error> {
    let Some((sequence, raw)) = named_record(db, id)? else {
        return Ok(None);
    };
    Ok(project(id, &raw, Audience::Shared)?.map(|room| (room.created_at, sequence, room.room)))
}

fn named_record(db: &Connection, id: &str) -> Result<Option<(i64, String)>, Error> {
    let raw: Option<(i64, Option<String>)> = db.prepare_cached(
        "SELECT rowid, CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END FROM rooms WHERE id = ?2",
    )?.query_row(params![MAX_ROW_BYTES, id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
    let Some((sequence, raw)) = raw else {
        return Ok(None);
    };
    let raw = raw.ok_or(Error::Limit("Office chat room metadata is too large"))?;
    Ok(Some((sequence, raw)))
}

pub enum Visibility {
    Missing,
    Ordinary,
    Unlisted,
}

pub fn visibility(root: &Path, id: &str) -> Result<Visibility, Error> {
    read_catalog(root, Visibility::Missing, |db| {
        match named_record(db, id)? {
            Some((_, data)) if project(id, &data, Audience::Shared)?.is_some() => {
                Ok(Visibility::Ordinary)
            }
            Some(_) => Ok(Visibility::Unlisted),
            None => Ok(Visibility::Missing),
        }
    })
}

fn read_rooms(db: &Connection, audience: Audience) -> Result<Vec<Room>, Error> {
    let mut rooms = Vec::new();
    visit_rooms(db, |id, sequence, raw| {
        if let Some(room) = project(id, raw, audience)? {
            rooms.push((room.created_at, sequence, room.room));
        }
        Ok(())
    })?;
    Ok(order_rooms(rooms))
}

fn visit_rooms(
    db: &Connection,
    mut visit: impl FnMut(&str, i64, &str) -> Result<(), Error>,
) -> Result<(), Error> {
    // The BLOB length and CASE keep oversized rows out of the Rust process.
    let mut statement = db.prepare(
        "SELECT id, rowid, CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END FROM rooms ORDER BY rowid",
    )?;
    let mut rows = statement.query([MAX_ROW_BYTES])?;
    let mut total = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let sequence = row.get(1)?;
        let raw: Option<String> = row.get(2)?;
        let raw = raw.ok_or(Error::Limit("Office chat room metadata is too large"))?;
        total += raw.len();
        if total > MAX_CATALOG_BYTES {
            return Err(Error::Limit("Office chat room catalog is too large"));
        }
        visit(&id, sequence, &raw)?;
    }
    Ok(())
}

fn order_rooms(mut rooms: Vec<(f64, i64, Room)>) -> Vec<Room> {
    rooms.sort_by(|(left, first, _), (right, second, _)| {
        left.total_cmp(right).then(first.cmp(second))
    });
    rooms.into_iter().map(|(_, _, room)| room).collect()
}

struct Projection {
    created_at: f64,
    room: Room,
    direct: Option<Direct>,
    members: Option<Box<RawValue>>,
    stored_name: Vec<u16>,
}

impl Projection {
    fn after(&self) -> f64 {
        self.direct
            .as_ref()
            .map_or(f64::NEG_INFINITY, |dm| dm.after)
    }

    fn members(&self) -> Result<Vec<Member>, Error> {
        let mut members: Vec<Member> = self
            .members
            .as_deref()
            .map(decode_members)
            .transpose()?
            .unwrap_or_default();
        if let Some(direct) = &self.direct {
            members.retain(|member| direct.participants.contains(&member.session_id));
        }
        Ok(members)
    }
}

fn decode_members(raw: &RawValue) -> Result<Vec<Member>, Error> {
    Ok(serde_json::from_str(raw.get())?)
}

fn project(id: &str, raw: &str, audience: Audience) -> Result<Option<Projection>, Error> {
    let record: Record = serde_json::from_str(raw)?;
    if record.id != id {
        return Err(Error::Refused(
            "Office chat room key does not match its metadata".into(),
        ));
    }
    if record.owner || record.archived_at.is_some_and(|at| at != 0.0) {
        return Ok(None);
    }
    let direct = match (record.kind.as_deref(), audience) {
        (None, _) => None,
        (Some("dm"), Audience::PrimaryOwner) => {
            let Some(dm) = Direct::read(&record) else {
                return Ok(None);
            };
            Some(dm)
        }
        (Some(_), _) => return Ok(None),
    };
    let topic = record.topic.map_or_else(|| to_raw_value(""), Ok)?;
    let Ok(Value::String(stored_name)) = js_json::parse(record.name.get(), 1) else {
        return Err(Error::Refused("Invalid Office chat room text".into()));
    };
    if !matches!(js_json::parse(topic.get(), 1), Ok(Value::String(_))) {
        return Err(Error::Refused("Invalid Office chat room text".into()));
    }
    let name = match &direct {
        Some(dm) if stored_name.is_empty() => dm.label(record.members.as_deref())?,
        _ => record.name,
    };
    Ok(Some(Projection {
        created_at: record.created_at,
        room: Room {
            id: record.id,
            name,
            topic,
            kind: direct.as_ref().map(|_| Kind::Dm),
        },
        direct,
        members: record.members,
        stored_name,
    }))
}
