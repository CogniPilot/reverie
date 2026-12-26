//! Versioned exact chat reads, with delivery settlement under the room reservation.
use super::{
    super::{
        ChatProof, Error,
        agent_messages::{AgentChatWrite, AgentRoom},
        named_record,
        proof::selected_message,
        read_catalog,
    },
    Presentation,
    message::{Authors, Row},
    phone::Wake,
};
use crate::{
    chat_audit, chat_pending_delivery::Store as Deliveries,
    owner_account::office_identity::primary_timezone, private_fs,
};
use reverie_core::office_access::employee::Caller;
use serde::Serialize;
use serde_json::{json, value::RawValue};
use std::{io, path::Path};

pub struct AgentExactMessage {
    pub(super) caller: Caller,
    pub(super) room: AgentRoom,
    pub(super) row: Row,
    pub(super) proof: ChatProof,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExactReply<'a> {
    message: Box<RawValue>,
    read_token: &'a str,
    time_zone: String,
}

pub fn new_exact_read_token() -> io::Result<String> {
    private_fs::random_uuid().map_err(io::Error::other)
}

pub fn agent_exact_message(
    root: &Path,
    caller: Caller,
    room: &str,
    message: &str,
) -> Result<Option<AgentExactMessage>, Error> {
    let selected = read_catalog(root, None, |db| {
        let Some((_, metadata)) = named_record(db, room)? else {
            return Ok(None);
        };
        let room_record: AgentRoom = serde_json::from_str(&metadata)?;
        if !room_record.admits(&caller, room) {
            return Ok(None);
        }
        let Some(raw) = selected_message(db, room, message)? else {
            return Ok(None);
        };
        let row = Row::from_raw(room, message, None, &raw)?;
        if row.deleted() {
            return Ok(None);
        }
        let mut proof = ChatProof::default();
        proof.room(room, &metadata);
        proof.message(room, message, row.digest());
        Ok(Some((room_record, row, proof)))
    })?;
    Ok(selected.map(|(room, row, proof)| AgentExactMessage {
        caller,
        room,
        row,
        proof,
    }))
}

impl AgentExactMessage {
    pub fn revision(&self) -> [u8; 32] {
        self.row.digest()
    }

    pub fn finish(
        &self,
        root: &Path,
        token: &str,
        presentation: Presentation,
    ) -> Result<Option<Box<RawValue>>, Error> {
        let wake = Wake::read(
            root,
            &self.caller,
            &self.room,
            presentation.phone_at,
            std::slice::from_ref(&self.row),
        );
        let message = self.row.render(
            &mut Authors::new(root, presentation.owner_evidence),
            wake.as_ref(),
        )?;
        let time_zone = primary_timezone(root).map_err(io::Error::other)?;
        let reply = serde_json::value::to_raw_value(&ExactReply {
            message,
            read_token: token,
            time_zone,
        })?;
        Ok(self.proof.current(root).then_some(reply))
    }

    pub fn acknowledge(
        self,
        root: &Path,
        now_ms: u64,
        current: impl FnOnce() -> bool,
    ) -> Result<bool, Error> {
        let chat = AgentChatWrite::open(root, &self.caller)?;
        if !chat.covers(&self.proof)? || !chat.current() {
            return Ok(false);
        }
        let audit = json!({
            "at": now_ms, "action": "exact-read-ack-request",
            "sessionId": self.caller.session(), "roomId": self.room.id, "messageId": self.row.id,
        });
        chat_audit::append(&root.join("chatrooms.json.audit.jsonl"), &audit.to_string())?;
        Deliveries::acknowledge_existing(
            &root.join("chat-pending-delivery.db"),
            self.caller.session(),
            &self.room.id,
            &self.row.id,
            || current() && chat.current(),
        )
        .map_err(|error| io::Error::other(error).into())
    }
}
