//! Open a primary-owner conversation with an admitted session.
use super::{
    Audience, Batch, Error, JournalOutcome, LiveChat, Mutation, Store, encode, named_record, parse,
    project, random_uuid,
};
use crate::chat_database::{
    RoomRecord,
    office_rooms::{Record, visit_rooms},
};
use reverie_contracts::{
    chat_room::{Directory, DirectoryOutcome, directory_command},
    js_json::{Object, Value},
};
use reverie_core::chat_room::{DirectoryKind, Room};
use rusqlite::Connection;
use serde_json::json;
use std::{fs, io, path::Path};

pub enum DirectOpened {
    Existing(String),
    Created(String),
    Refused(String),
    Changed,
    Held,
}

impl LiveChat {
    pub fn open_primary_direct<G>(
        &mut self,
        session: &str,
        name: &[u16],
        at: i64,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<DirectOpened, Error> {
        let Some(guard) = admit(&self.root) else {
            return Ok(DirectOpened::Changed);
        };
        let mut database = match self.open()? {
            Some(database) => database,
            None => initialize_empty(&self.root)?,
        };
        let catalogue = Catalogue::read(&database.db)?;
        match catalogue.open(session, at)? {
            DirectoryOutcome::Applied(Directory::DirectExisting(id)) => {
                let id = String::from_utf16(&id)
                    .map_err(|_| Error::Refused("Invalid direct conversation ID".into()))?;
                let Some((_, raw)) = named_record(&database.db, &id)? else {
                    return Ok(DirectOpened::Changed);
                };
                let room = project(&id, &raw, Audience::PrimaryOwner)?;
                if room.is_some_and(|room| room.direct.is_some())
                    && database.history_current()
                    && catalogue.still_current(&database.db)?
                    && current(&self.root, &guard)
                {
                    Ok(DirectOpened::Existing(id))
                } else {
                    Ok(DirectOpened::Changed)
                }
            }
            DirectoryOutcome::Applied(Directory::DirectCreated(room)) => {
                let row = room_record(room, name)?;
                let id = row.id.clone();
                let batch = Batch {
                    rooms: vec![row],
                    messages: vec![],
                    deleted_rooms: vec![],
                    txn: None,
                };
                let outcome = self.commit_mutation(
                    &mut database,
                    Mutation {
                        id: &id,
                        name: &[],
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
                    JournalOutcome::Committed => DirectOpened::Created(id),
                    JournalOutcome::Rejected { .. } => DirectOpened::Changed,
                    JournalOutcome::Held { .. } => DirectOpened::Held,
                })
            }
            DirectoryOutcome::Refused { message, .. } => Ok(DirectOpened::Refused(message)),
            DirectoryOutcome::Applied(_) => Err(Error::Refused(
                "Invalid direct conversation decision".into(),
            )),
        }
    }
}

pub(super) fn initialize_empty(root: &Path) -> Result<Store, Error> {
    for artifact in ["chat-archive", "chat.db-wal", "chat.db-shm"] {
        match fs::symlink_metadata(root.join(artifact)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err(Error::Refused(
                    "Recover the existing Office chat store first".into(),
                ));
            }
        }
    }
    Store::open(&root.join("chat.db"))
}

#[derive(PartialEq)]
struct Catalogue(Vec<DirectFact>);

#[derive(PartialEq)]
struct DirectFact {
    id: Vec<u16>,
    created_at: f64,
    pair: Option<[Vec<u16>; 2]>,
}

impl Catalogue {
    fn read(db: &Connection) -> Result<Self, Error> {
        let mut rooms = Vec::new();
        visit_rooms(db, |id, _, raw| {
            let record: Record = serde_json::from_str(raw)?;
            if record.id != id {
                return Err(Error::Refused(
                    "Office chat room key does not match its metadata".into(),
                ));
            }
            if let Some(fact) = direct_fact(record)? {
                rooms.push(fact);
            }
            Ok(())
        })?;
        Ok(Self(rooms))
    }

    fn still_current(&self, db: &Connection) -> Result<bool, Error> {
        Ok(Self::read(db)? == *self)
    }

    fn open(&self, session: &str, at: i64) -> Result<DirectoryOutcome, Error> {
        let command = json!({"op":"openDm", "participants":["user",session], "now":at}).to_string();
        let rooms = self
            .0
            .iter()
            .map(|fact| Room {
                id: &fact.id,
                created_at: fact.created_at,
                kind: DirectoryKind::Direct(
                    fact.pair
                        .as_ref()
                        .map(|[a, b]| [a.as_slice(), b.as_slice()]),
                ),
            })
            .collect::<Vec<_>>();
        directory_command(&command, &rooms, || {
            random_uuid().map_err(|error| error.to_string())
        })
        .map_err(|error| Error::Refused(error.to_string()))
    }
}

fn direct_fact(record: Record) -> Result<Option<DirectFact>, Error> {
    if record.owner || record.kind.as_deref() != Some("dm") {
        return Ok(None);
    }
    let Some(dm) = record.dm else {
        return Ok(None);
    };
    let Value::Array(members) = parse(dm.get())? else {
        return Ok(None);
    };
    if members.len() < 2 {
        return Ok(None);
    }
    let pair = match <[Value; 2]>::try_from(members) {
        Ok([Value::String(a), Value::String(b)]) => Some([a, b]),
        _ => None,
    };
    Ok(Some(DirectFact {
        id: record.id.encode_utf16().collect(),
        created_at: record.created_at,
        pair,
    }))
}

fn room_record(mut room: Object, name: &[u16]) -> Result<RoomRecord, Error> {
    let invalid = || Error::Refused("Invalid generated direct conversation".into());
    let Some(Value::String(id)) = room.get("id") else {
        return Err(invalid());
    };
    let id = String::from_utf16(id).map_err(|_| invalid())?;
    let Some(Value::Array(members)) = room.get_mut("members") else {
        return Err(invalid());
    };
    let [Value::Object(member)] = members.as_mut_slice() else {
        return Err(invalid());
    };
    if !name.is_empty() {
        member.set("lastName", Value::String(name.to_vec()));
    }
    room.remove_named("messages");
    Ok(RoomRecord {
        id,
        data: encode(&Value::Object(room)),
    })
}
