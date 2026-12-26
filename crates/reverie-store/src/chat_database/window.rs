//! Durable changes and the last committed recent-message window share one owner.
mod retirement;

use super::{
    Batch, Error, RoomRecord, Store, StoredRoom,
    journaled::{JournalOutcome, JournalPlan, JournalRoom},
    recovery::{canonical, identifier, message_with_data},
};
use crate::{
    chat_archive::Archive,
    chat_journal::{MAX_DEPTH, field, number, units},
};
use indexmap::IndexMap;
pub use retirement::Retirement;
use reverie_contracts::js_json::{self, Value};
use serde::Serialize;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

pub struct WindowInput<'a> {
    pub live: &'a [String],
    pub limit: usize,
    pub selected: Vec<WindowRoom<'a>>,
}

pub struct WindowRoom<'a> {
    pub id: &'a str,
    pub data: &'a str,
    pub week: Option<&'a str>,
    pub messages: Vec<WindowMessage<'a>>,
    /// Current window order when a mutation supplies only the messages it changed.
    pub visible: Option<&'a [String]>,
}

pub struct WindowMessage<'a> {
    pub id: &'a str,
    pub data: &'a str,
}

pub struct Journal<'a> {
    pub archive: &'a Archive,
    pub at: f64,
    pub default_week: String,
}

#[derive(Serialize)]
pub struct SyncResult {
    #[serde(flatten)]
    pub outcome: JournalOutcome,
    pub trimmed: Vec<Trimmed>,
    #[serde(
        rename = "retirementPending",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub retirement_pending: bool,
}

#[derive(Serialize)]
pub struct Trimmed {
    pub id: String,
    pub count: usize,
}

#[derive(Default)]
pub(super) struct CommittedWindow {
    rooms: IndexMap<String, SavedRoom>,
}

#[derive(Default)]
struct SavedRoom {
    data: String,
    messages: HashMap<String, SavedMessage>,
}

struct SavedMessage {
    at: f64,
    data: String,
}

impl Store {
    pub fn load_window(&mut self, limit: u32) -> Result<Vec<StoredRoom>, Error> {
        let rooms = self.rooms(Some(limit))?;
        self.window = CommittedWindow::restore(&rooms)?;
        Ok(rooms)
    }

    pub fn committed_window(&self) -> Vec<StoredRoom> {
        self.window.view()
    }

    pub fn sync_window(
        &mut self,
        input: WindowInput<'_>,
        journal: Option<Journal<'_>>,
    ) -> Result<SyncResult, Error> {
        let (batch, journal_rooms) = self.window.diff(&input, journal.as_ref())?;
        let outcome = match journal {
            _ if empty(&batch) => JournalOutcome::Committed,
            Some(journal) => self.commit_journaled(
                journal.archive,
                &batch,
                &JournalPlan {
                    at: journal.at,
                    default_week: journal.default_week,
                    rooms: journal_rooms,
                },
            )?,
            None => {
                self.commit(&batch)?;
                JournalOutcome::Committed
            }
        };
        Ok(self.finish_window(outcome, batch, input))
    }

    fn finish_window(
        &mut self,
        outcome: JournalOutcome,
        batch: Batch,
        input: WindowInput<'_>,
    ) -> SyncResult {
        let trimmed = if matches!(outcome, JournalOutcome::Committed) {
            self.window.publish(batch, input)
        } else {
            Vec::new()
        };
        SyncResult {
            outcome,
            trimmed,
            retirement_pending: false,
        }
    }
}

impl CommittedWindow {
    fn restore(rows: &[StoredRoom]) -> Result<Self, Error> {
        let mut rooms = IndexMap::with_capacity(rows.len());
        for row in rows {
            let data = decode(&row.data)?;
            let id = identity(&data)?;
            let messages = row
                .messages
                .iter()
                .map(|raw| {
                    let value = decode(raw)?;
                    let message = SavedMessage {
                        at: number(field(&value, "at"))
                            .filter(|at| at.is_finite())
                            .unwrap_or(0.0),
                        data: canonical(&value),
                    };
                    Ok((identity(&value)?, message))
                })
                .collect::<Result<_, Error>>()?;
            rooms.insert(
                id,
                SavedRoom {
                    data: canonical(&data),
                    messages,
                },
            );
        }
        Ok(Self { rooms })
    }

    fn view(&self) -> Vec<StoredRoom> {
        self.rooms.values().map(SavedRoom::view).collect()
    }

    fn diff(
        &self,
        input: &WindowInput<'_>,
        journal: Option<&Journal<'_>>,
    ) -> Result<(Batch, Vec<JournalRoom>), Error> {
        let live: HashSet<_> = input.live.iter().map(String::as_str).collect();
        let mut selected = HashSet::new();
        let deleted_rooms = self
            .rooms
            .keys()
            .filter(|id| !live.contains(id.as_str()))
            .cloned()
            .collect();
        let mut batch = Batch {
            rooms: Vec::new(),
            messages: Vec::new(),
            deleted_rooms,
            txn: None,
        };
        let mut journal_rooms = Vec::new();
        for room in &input.selected {
            if !live.contains(room.id) || !selected.insert(room.id) {
                return Err(Error::Limit("Invalid selected chat room"));
            }
            if let Some(journal_room) =
                diff_room(room, self.rooms.get(room.id), &mut batch, journal)?
            {
                journal_rooms.push(journal_room);
            }
        }
        Ok((batch, journal_rooms))
    }

    fn publish(&mut self, batch: Batch, input: WindowInput<'_>) -> Vec<Trimmed> {
        for room in batch.rooms {
            self.rooms.entry(room.id).or_default().data = room.data;
        }
        for message in batch.messages {
            self.rooms
                .entry(message.room_id)
                .or_default()
                .messages
                .insert(
                    message.id,
                    SavedMessage {
                        at: message.at,
                        data: message.data,
                    },
                );
        }
        for id in batch.deleted_rooms {
            self.rooms.shift_remove(&id);
        }
        input
            .selected
            .into_iter()
            .filter_map(|room| self.trim(room, input.limit))
            .collect()
    }

    fn trim(&mut self, room: WindowRoom<'_>, limit: usize) -> Option<Trimmed> {
        let length = room.visible.map_or(room.messages.len(), <[String]>::len);
        let count = length.saturating_sub(limit);
        if count == 0 {
            return None;
        }
        if let Some(saved) = self.rooms.get_mut(room.id) {
            for index in 0..count {
                let id = room.visible.map_or_else(
                    || room.messages[index].id,
                    |visible| visible[index].as_str(),
                );
                saved.messages.remove(id);
            }
        }
        Some(Trimmed {
            id: room.id.to_owned(),
            count,
        })
    }
}

impl SavedRoom {
    fn view(&self) -> StoredRoom {
        let mut messages: Vec<_> = self.messages.iter().collect();
        messages.sort_by(|(a_id, a), (b_id, b)| {
            a.at.partial_cmp(&b.at)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a_id.encode_utf16().cmp(b_id.encode_utf16()))
        });
        StoredRoom {
            data: self.data.clone(),
            messages: messages
                .into_iter()
                .map(|(_, message)| message.data.clone())
                .collect(),
        }
    }
}

fn diff_room(
    room: &WindowRoom<'_>,
    saved: Option<&SavedRoom>,
    batch: &mut Batch,
    journal: Option<&Journal<'_>>,
) -> Result<Option<JournalRoom>, Error> {
    if let Some(visible) = room.visible {
        let ids: HashSet<_> = visible.iter().map(String::as_str).collect();
        if ids.len() != visible.len()
            || room
                .messages
                .iter()
                .any(|message| !ids.contains(message.id))
        {
            return Err(Error::Limit("Invalid scoped chat message change"));
        }
    }
    let before = batch.messages.len();
    for input in &room.messages {
        let previous = saved.and_then(|saved| saved.messages.get(input.id));
        if previous.is_some_and(|previous| previous.data == input.data) {
            continue;
        }
        let value = decode(input.data)?;
        let record = message_with_data(room.id, &value, input.data.to_owned())?;
        if record.id != input.id {
            return Err(Error::Limit("Chat message identity changed in transit"));
        }
        batch.messages.push(record);
    }
    let room_changed = saved.is_none_or(|saved| saved.data != room.data);
    let destination = journal.filter(|_| room_changed || batch.messages.len() != before);
    if !room_changed && destination.is_none() {
        return Ok(None);
    }
    let value = decode(room.data)?;
    if room_changed {
        if identity(&value)? != room.id {
            return Err(Error::Limit("Chat room identity changed in transit"));
        }
        batch.rooms.push(RoomRecord {
            id: room.id.to_owned(),
            data: room.data.to_owned(),
        });
    }
    Ok(destination.map(|journal| JournalRoom {
        id: room.id.to_owned(),
        week: room.week.unwrap_or(&journal.default_week).to_owned(),
        name: units(field(&value, "name")).unwrap_or_default().to_vec(),
    }))
}

fn empty(batch: &Batch) -> bool {
    batch.rooms.is_empty() && batch.messages.is_empty() && batch.deleted_rooms.is_empty()
}

fn decode(data: &str) -> Result<Value, Error> {
    js_json::parse(data, MAX_DEPTH).map_err(|_| Error::Limit("Invalid chat window JSON"))
}

fn identity(value: &Value) -> Result<String, Error> {
    Ok(String::from_utf16_lossy(identifier(
        value,
        "Chat window row has no identity",
    )?))
}
