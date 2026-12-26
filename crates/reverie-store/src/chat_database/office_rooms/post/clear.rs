//! A personal clear advances a view cursor through the last committed message.
use super::{
    Audience, Batch, Error, JournalOutcome, LiveChat, Mutation, RoomSnapshot, encode, parse,
};
use crate::chat_database::RoomRecord;
use reverie_contracts::js_json::{Object, Value};
use reverie_core::chat_window::owner_history_after;
use std::path::Path;

pub enum ClearHistory {
    Saved(i64),
    Missing,
    NotPersonal,
    Refused,
    Held,
}

impl LiveChat {
    pub fn clear_primary_history<G>(
        &mut self,
        id: &str,
        at: i64,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<ClearHistory, Error> {
        let Some(mut database) = self.open()? else {
            return Ok(ClearHistory::Missing);
        };
        let Some(room) = RoomSnapshot::read(&database.db, id, None, Audience::PrimaryOwner)? else {
            return Ok(ClearHistory::Missing);
        };
        if room.participants.is_none() {
            return Ok(ClearHistory::NotPersonal);
        }
        let after = owner_history_after(Some(room.after), room.latest.as_ref().map(|(_, at)| *at))
            .ok_or(Error::Limit("Invalid committed chat timestamp"))?;
        let batch = Batch {
            rooms: vec![RoomRecord {
                id: id.to_owned(),
                data: updated_metadata(&room.data, after)?,
            }],
            messages: vec![],
            deleted_rooms: vec![],
            txn: None,
        };
        let outcome = self.commit_mutation(
            &mut database,
            Mutation {
                id,
                name: &room.name,
                batch: &batch,
                at,
                deliveries: &[],
            },
            admit,
            |db, root, authority| Ok(room.still_current(db)? && current(root, authority)),
        )?;
        Ok(match outcome {
            JournalOutcome::Committed => ClearHistory::Saved(after as i64),
            JournalOutcome::Rejected { .. } => ClearHistory::Refused,
            JournalOutcome::Held { .. } => ClearHistory::Held,
        })
    }
}

fn updated_metadata(raw: &str, after: f64) -> Result<String, Error> {
    let Value::Object(mut metadata) = parse(raw)? else {
        return Err(Error::Refused("Invalid chat room metadata".into()));
    };
    if let Some(Value::Object(cutoffs)) = metadata.get_mut("ownerHistoryAfter") {
        cutoffs.set("owner", Value::Number(after));
    } else {
        let mut cutoffs = Object::default();
        cutoffs.set("owner", Value::Number(after));
        metadata.set("ownerHistoryAfter", Value::Object(cutoffs));
    }
    Ok(encode(&Value::Object(metadata)))
}
