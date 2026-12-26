//! What a report about an agent's message needs, read from the committed room and message.
use super::{Audience, Error, LiveChat, RoomSnapshot, edit::stored_message};
use serde::Deserialize;
use serde_json::value::RawValue;

/// The facts a report is written from.
pub struct ReportFacts {
    /// The room's coordinator, who receives the report, and the name the console knows it by.
    pub coordinator: String,
    pub coordinator_name: String,
    pub room_name: String,
    /// The reported agent's name, as the console names a session.
    pub author: String,
    pub text: String,
    pub at: f64,
    /// The reported message as stored, for the audit record.
    pub original: Box<RawValue>,
}

pub enum Reportable {
    Facts(Box<ReportFacts>),
    Missing,
    NoMessage,
    Refused {
        code: &'static str,
        error: &'static str,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    session_id: String,
    role: Option<String>,
    last_name: Option<String>,
}

#[derive(Deserialize)]
struct Room {
    #[serde(default)]
    name: String,
    #[serde(default)]
    members: Vec<Member>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sender {
    kind: String,
    session_id: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    from: Sender,
    #[serde(default)]
    text: String,
    at: f64,
    deleted: Option<serde_json::Value>,
}

impl LiveChat {
    /// Read and check what a report needs, refusing as the console refuses.
    pub fn report_facts(&mut self, room: &str, message: &str) -> Result<Reportable, Error> {
        let Some(database) = self.open()? else {
            return Ok(Reportable::Missing);
        };
        let Some(snapshot) = RoomSnapshot::read(&database.db, room, None, Audience::PrimaryOwner)?
        else {
            return Ok(Reportable::Missing);
        };
        let Some(stored) = stored_message(&database.db, room, message, snapshot.after)? else {
            return Ok(Reportable::NoMessage);
        };
        let record: Room = serde_json::from_str(&snapshot.data)?;
        let original: Message = serde_json::from_str(&stored)?;
        let refused = |code, error| Ok(Reportable::Refused { code, error });
        if original
            .deleted
            .as_ref()
            .is_some_and(|value| !value.is_null())
        {
            return refused("CONFLICT", "That message was deleted");
        }
        let author = match (&original.from.kind[..], &original.from.session_id) {
            ("agent", Some(session)) => session.clone(),
            _ => return refused("INVALID_INPUT", "Only an agent's message can be reported"),
        };
        let Some(coordinator) = record
            .members
            .iter()
            .find(|member| member.role.as_deref() == Some("coordinator"))
        else {
            return refused("INVALID_INPUT", "This room has no coordinator to report to");
        };
        if coordinator.session_id == author {
            return refused(
                "INVALID_INPUT",
                "A coordinator's own message cannot be reported to the coordinator",
            );
        }
        let name = self.session_name(&author, &record, original.from.name.as_deref())?;
        let coordinator_name = self.session_name(&coordinator.session_id, &record, None)?;
        Ok(Reportable::Facts(Box::new(ReportFacts {
            coordinator: coordinator.session_id.clone(),
            coordinator_name,
            room_name: record.name,
            author: name,
            text: original.text,
            at: original.at,
            original: RawValue::from_string(stored)?,
        })))
    }

    /// The name the Office's session list gives it, else the name its membership last held, else the
    /// name it signed, else the start of its ID.
    fn session_name(
        &self,
        session: &str,
        room: &Room,
        signed: Option<&str>,
    ) -> Result<String, Error> {
        let saved = crate::office_sessions::session_name(self.root(), session)
            .map_err(|_| Error::Refused("Saved sessions are unreadable".into()))?;
        let member = room
            .members
            .iter()
            .find(|member| member.session_id == session)
            .and_then(|member| member.last_name.clone());
        let clean = |name: Option<String>| {
            name.map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
        };
        Ok(clean(saved)
            .or_else(|| clean(member))
            .or_else(|| clean(signed.map(str::to_owned)))
            .unwrap_or_else(|| session.chars().take(8).collect()))
    }
}

impl LiveChat {
    /// Append the report to the chat audit log before it is sent, as the console does; it cannot be unsent.
    pub fn record_report(
        &self,
        room: &str,
        by: &str,
        reason: &str,
        facts: &ReportFacts,
        at: i64,
    ) -> Result<(), Error> {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Record<'a> {
            at: i64,
            action: &'static str,
            room_id: &'a str,
            by: &'a str,
            reason: &'a str,
            message: &'a RawValue,
        }
        let record = serde_json::to_string(&Record {
            at,
            action: "report",
            room_id: room,
            by,
            reason,
            message: &facts.original,
        })?;
        crate::chat_audit::append(&self.root().join(super::edit::AUDIT_FILE), &record)
            .map_err(|_| Error::Refused("The report could not be recorded".into()))
    }
}
