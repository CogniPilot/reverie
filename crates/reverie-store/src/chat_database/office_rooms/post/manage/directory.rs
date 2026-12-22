//! Creating a channel and ordering the sidebar are decided over the whole room directory.
use super::super::{Transaction, open::initialize_empty, random_uuid};
use super::authority_changed;
use super::{
    Batch, Error, JournalOutcome, LiveChat, Mutation, RoomManaged, RoomRecord, encode,
    invalid_decision, named_record, parse, settings_view, text,
};
use crate::chat_database::office_rooms::visit_rooms;
use reverie_contracts::{
    chat_room::{Directory, DirectoryOutcome, directory_command},
    js_json::{Object, Value},
};
use reverie_core::chat_room::{DirectoryKind, Room};
use rusqlite::Connection;
use std::path::Path;

pub enum RoomsOrdered {
    Placed(usize),
    Changed,
    Held,
}

impl LiveChat {
    /// Create an empty channel. The caller is admitted before a first database exists.
    pub fn create_room<G>(
        &mut self,
        name: &str,
        at: i64,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<RoomManaged, Error> {
        let guard = admit(&self.root).ok_or_else(authority_changed)?;
        let mut database = match self.open()? {
            Some(database) => database,
            None => initialize_empty(&self.root)?,
        };
        let catalogue = Catalogue::read(&database.db)?;
        let mut command = Object::default();
        command.set("op", text("create"));
        command.set("name", text(name));
        command.set("now", Value::Number(at as f64));
        let mut room = match catalogue.decide(command, true)? {
            DirectoryOutcome::Applied(Directory::Created(room)) => room,
            DirectoryOutcome::Applied(_) => return Err(invalid_decision()),
            DirectoryOutcome::Refused { code, message } => {
                return Ok(RoomManaged::Refused {
                    code: code.to_owned(),
                    message,
                });
            }
        };
        // Messages are rows of their own; the console stores the record without them.
        room.remove_named("messages");
        let (Some(Value::String(id)), Some(Value::String(name))) =
            (room.get("id"), room.get("name"))
        else {
            return Err(invalid_decision());
        };
        let id = String::from_utf16(id).map_err(|_| invalid_decision())?;
        let name = name.clone();
        let saved = settings_view(&room)?;
        let batch = room_batch(vec![RoomRecord {
            id: id.clone(),
            data: encode(&Value::Object(room)),
        }]);
        let outcome = self.commit_mutation(
            &mut database,
            Mutation {
                id: &id,
                name: &name,
                batch: &batch,
                at,
                deliveries: &[],
            },
            |_| Some(guard),
            |db, root, guard| {
                Ok(named_record(db, &id)?.is_none()
                    && catalogue.still_current(db)?
                    && current(root, guard))
            },
        )?;
        Ok(match outcome {
            JournalOutcome::Committed => RoomManaged::Saved(saved),
            JournalOutcome::Rejected { .. } => RoomManaged::Changed,
            JournalOutcome::Held { .. } => RoomManaged::Held,
        })
    }

    /// Give the listed channels sidebar positions 1..n in one transaction.
    pub fn order_rooms<G>(
        &mut self,
        ids: &[String],
        at: i64,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<RoomsOrdered, Error> {
        let guard = admit(&self.root).ok_or_else(authority_changed)?;
        let Some(mut database) = self.open()? else {
            return Ok(RoomsOrdered::Placed(0));
        };
        let catalogue = Catalogue::read(&database.db)?;
        let mut command = Object::default();
        command.set("op", text("order"));
        command.set("ids", Value::Array(ids.iter().map(|id| text(id)).collect()));
        let DirectoryOutcome::Applied(Directory::Positioned(placed)) =
            catalogue.decide(command, false)?
        else {
            return Err(invalid_decision());
        };
        let moved = catalogue.positioned(&placed)?;
        if moved.is_empty() {
            let unchanged = database.history_current()
                && catalogue.still_current(&database.db)?
                && current(&self.root, &guard);
            return Ok(if unchanged {
                RoomsOrdered::Placed(placed.len())
            } else {
                RoomsOrdered::Changed
            });
        }
        let rooms: Vec<_> = moved.iter().map(|(row, _)| row.journal_name()).collect();
        let batch = room_batch(
            moved
                .iter()
                .map(|(row, data)| RoomRecord {
                    id: row.id.clone(),
                    data: data.clone(),
                })
                .collect(),
        );
        let outcome = self.commit_transaction(
            &mut database,
            Transaction {
                rooms: &rooms,
                batch: &batch,
                at,
                deliveries: &[],
            },
            |_| Some(guard),
            |db, root, guard| Ok(catalogue.still_current(db)? && current(root, guard)),
        )?;
        Ok(match outcome {
            JournalOutcome::Committed => RoomsOrdered::Placed(placed.len()),
            JournalOutcome::Rejected { .. } => RoomsOrdered::Changed,
            JournalOutcome::Held { .. } => RoomsOrdered::Held,
        })
    }
}

fn room_batch(rooms: Vec<RoomRecord>) -> Batch {
    Batch {
        rooms,
        messages: vec![],
        deleted_rooms: vec![],
        txn: None,
    }
}

/// Every committed room record. A directory commit requires the same records.
struct Catalogue(Vec<Row>);

struct Row {
    id: String,
    units: Vec<u16>,
    raw: String,
    record: Object,
}

impl Row {
    /// Another console owner's room is outside this Office, as it is for the room reads.
    fn foreign(&self) -> bool {
        self.record.get("owner").is_some()
    }

    fn peers(&self) -> Option<&[Value]> {
        match self.record.get("dm") {
            Some(Value::Array(peers))
                if peers.len() >= 2 && self.record.get("kind") == Some(&text("dm")) =>
            {
                Some(peers)
            }
            _ => None,
        }
    }

    fn room(&self) -> Room<'_> {
        let kind = match self.peers() {
            None => DirectoryKind::Channel,
            Some([Value::String(first), Value::String(second)]) => {
                DirectoryKind::Direct(Some([first, second]))
            }
            Some(_) => DirectoryKind::Direct(None),
        };
        let created_at = match self.record.get("createdAt") {
            Some(Value::Number(at)) => *at,
            _ => f64::NAN,
        };
        Room {
            id: &self.units,
            created_at,
            kind,
        }
    }

    fn journal_name(&self) -> (&str, &[u16]) {
        match self.record.get("name") {
            Some(Value::String(name)) => (&self.id, name),
            _ => (&self.id, &[]),
        }
    }
}

impl Catalogue {
    fn read(db: &Connection) -> Result<Self, Error> {
        let mut rows = Vec::new();
        visit_rooms(db, |id, _, raw| {
            let Value::Object(record) = parse(raw)? else {
                return Err(Error::Refused("Invalid chat room metadata".into()));
            };
            if record.get("id") != Some(&text(id)) {
                return Err(Error::Refused(
                    "Office chat room key does not match its metadata".into(),
                ));
            }
            rows.push(Row {
                id: id.to_owned(),
                units: id.encode_utf16().collect(),
                raw: raw.to_owned(),
                record,
            });
            Ok(())
        })?;
        Ok(Self(rows))
    }

    fn still_current(&self, db: &Connection) -> Result<bool, Error> {
        let mut rows = self.0.iter();
        let mut same = true;
        visit_rooms(db, |id, _, raw| {
            same &= rows
                .next()
                .is_some_and(|row| row.id == id && row.raw == raw);
            Ok(())
        })?;
        Ok(same && rows.next().is_none())
    }

    /// Apply a directory command. Creation counts every room; ordering sees only this Office's.
    fn decide(&self, command: Object, every_room: bool) -> Result<DirectoryOutcome, Error> {
        let rooms: Vec<_> = self
            .0
            .iter()
            .filter(|row| every_room || !row.foreign())
            .map(Row::room)
            .collect();
        directory_command(&encode(&Value::Object(command)), &rooms, || {
            random_uuid().map_err(|error| error.to_string())
        })
        .map_err(|error| Error::Refused(error.to_string()))
    }

    /// The records whose stored position differs from their place in `placed`.
    fn positioned(&self, placed: &[Vec<u16>]) -> Result<Vec<(&Row, String)>, Error> {
        let mut moved = Vec::new();
        for (index, id) in placed.iter().enumerate() {
            let row = self
                .0
                .iter()
                .find(|row| row.units == *id)
                .ok_or_else(invalid_decision)?;
            let mut record = row.record.clone();
            record.set("position", Value::Number((index + 1) as f64));
            let data = encode(&Value::Object(record));
            if data != row.raw {
                moved.push((row, data));
            }
        }
        Ok(moved)
    }
}
