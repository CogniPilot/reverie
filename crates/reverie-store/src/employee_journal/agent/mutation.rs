//! Journal mutations from a proven live worker.
use super::{
    AgentReply, AgentRequest, Error, Import, Journal, Message, Operation, Refused, Save,
    VisibleMessage, import_reply, invalid, save_reply,
};
use crate::{chat_database::office_rooms::AgentChatWrite, chat_retired::RetiredSenders};
use reverie_core::office_access::employee::Caller;
use serde_json::value::RawValue;
use std::{path::Path, time::Duration};

#[derive(Clone, Copy)]
pub enum JournalWriteKind {
    Save,
    Import,
}

enum Mutation {
    Save(Save),
    Import(Import),
}

pub struct AgentJournalWrite(Mutation);

impl JournalWriteKind {
    pub fn decode(self, wire: &str) -> Result<AgentJournalWrite, Refused> {
        let input: &RawValue = serde_json::from_str(wire).map_err(|_| invalid())?;
        let action = match self {
            Self::Save => "save",
            Self::Import => "import",
        };
        let request = format!(r#"{{"operation":"{action}","input":{input}}}"#);
        match AgentRequest::decode(&request)?.0 {
            Operation::Save(save) => Ok(AgentJournalWrite(Mutation::Save(save))),
            Operation::Import(import) => Ok(AgentJournalWrite(Mutation::Import(import))),
            _ => Err(invalid()),
        }
    }
}

impl AgentJournalWrite {
    /// The last authority check runs after staging all effects and before SQLite commit.
    pub fn apply(
        self,
        root: &Path,
        actor: &Caller,
        now: i64,
        current: impl FnOnce() -> bool,
    ) -> Result<AgentReply, Error> {
        let journal = Journal {
            db: super::super::schema::open_with_wait(
                &root.join("employee-journal.db"),
                Duration::from_millis(250),
            )?,
        };
        match self.0 {
            Mutation::Save(input) => save(&journal, root, actor, input, now, current),
            Mutation::Import(input) => {
                import_reply(journal.import_guarded(input.request(actor, now)?, current)?)
            }
        }
    }
}

fn save(
    journal: &Journal,
    root: &Path,
    actor: &Caller,
    input: Save,
    now: i64,
    current: impl FnOnce() -> bool,
) -> Result<AgentReply, Error> {
    let retired = RetiredSenders::new(root);
    let chat = AgentChatWrite::open(root, actor).map_err(|_| Error::InvalidObservation)?;
    save_reply(journal.save_guarded(
        input.request(actor, now)?,
        |room, id| visible(&chat, &retired, actor, room, id),
        || current() && chat.current() && retired.current(),
    )?)
}

fn visible(
    chat: &AgentChatWrite<'_>,
    retired: &RetiredSenders,
    actor: &Caller,
    room: &str,
    id: &str,
) -> Result<Option<VisibleMessage>, Error> {
    let Some(wire) = chat
        .visible(room, id)
        .map_err(|_| Error::InvalidObservation)?
    else {
        return Ok(None);
    };
    let message = Message::decode(&wire, room, id)?;
    let from_self = message.written_by(actor)
        || retired
            .own_predecessor(&message.from, actor)
            .map_err(|_| Error::InvalidObservation)?;
    Ok(Some(message.visible(room, id, from_self)))
}
