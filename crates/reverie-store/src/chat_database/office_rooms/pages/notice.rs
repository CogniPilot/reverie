//! Resolve attention separately from chat delivery under the committed room reservation.
use super::{
    super::{
        Error,
        agent_messages::{AgentChatWrite, AgentRoom},
        phone,
    },
    exact::AgentExactMessage,
    message::{Row, text},
};
use crate::{
    chat_notice::{Disposition, Recipient, Record, Reference, commit_installed, source_digest},
    owner_account::office_identity::primary_agent_name,
};
use reverie_contracts::js_json::Value;
use reverie_core::{
    chat_delivery::{self, AlertMode, Message, Sender},
    mentions::MessageText,
    office_access::employee::Caller,
};
use serde_json::value::RawValue;
use std::{cell::Cell, io, path::Path};

const STALE_MIN_AGE_MS: f64 = reverie_contracts::chat_notice::STALE_MIN_AGE_MS as f64;

pub enum NoticeAction<'a> {
    Handled,
    Stale,
    Superseded(&'a AgentExactMessage),
}

pub enum NoticeOutcome {
    Saved(Box<RawValue>),
    Ineligible,
    TooRecent,
    Changed,
}

impl AgentExactMessage {
    pub fn resolve_notice(
        &self,
        root: &Path,
        action: NoticeAction<'_>,
        token: &str,
        clock: impl Fn() -> u64,
        current: impl Fn() -> bool,
    ) -> Result<NoticeOutcome, Error> {
        let (disposition, replacement) = match action {
            NoticeAction::Handled => (Disposition::Handled, None),
            NoticeAction::Stale => (Disposition::Stale, None),
            NoticeAction::Superseded(other) if self.same_target_or_different_caller(other) => {
                return Ok(NoticeOutcome::Changed);
            }
            NoticeAction::Superseded(other) => (Disposition::Superseded, Some(other)),
        };
        let at = clock();
        let audience = NoticeAudience::read(root, &self.caller, at)?;
        let eligible = |message: &Self| audience.allows(&message.room, &message.row);
        if !eligible(self)? || replacement.map(eligible).transpose()? == Some(false) {
            return Ok(NoticeOutcome::Ineligible);
        }
        if disposition == Disposition::Stale && self.row.at > at as f64 - STALE_MIN_AGE_MS {
            return Ok(NoticeOutcome::TooRecent);
        }
        let record = Record::exact_read(
            Recipient::primary_employee(self.caller.employee()),
            self.reference()?,
            disposition,
            replacement.map(Self::reference).transpose()?,
            at,
            token,
        );
        self.commit_notice(root, replacement, record, || {
            let at = clock();
            current()
                && (disposition != Disposition::Stale
                    || self.row.at <= at as f64 - STALE_MIN_AGE_MS)
                && self.remains_eligible(root, replacement, at)
        })
    }

    fn same_target_or_different_caller(&self, other: &Self) -> bool {
        self.room.id == other.room.id && self.row.id == other.row.id
            || self.caller.session() != other.caller.session()
            || self.caller.employee() != other.caller.employee()
            || self.caller.owner() != other.caller.owner()
    }

    fn reference(&self) -> Result<Reference, Error> {
        let digest =
            source_digest(self.row.body()).ok_or(Error::Refused("Invalid notice source".into()))?;
        Ok(Reference::new(&self.room.id, &self.row.id, digest))
    }

    fn remains_eligible(&self, root: &Path, replacement: Option<&Self>, at: u64) -> bool {
        NoticeAudience::read(root, &self.caller, at).is_ok_and(|audience| {
            audience.allows(&self.room, &self.row).unwrap_or(false)
                && replacement.is_none_or(|message| {
                    audience
                        .allows(&message.room, &message.row)
                        .unwrap_or(false)
                })
        })
    }

    fn commit_notice(
        &self,
        root: &Path,
        replacement: Option<&Self>,
        record: Record,
        current: impl Fn() -> bool,
    ) -> Result<NoticeOutcome, Error> {
        let chat = AgentChatWrite::open(root, &self.caller)?;
        if !chat.covers(&self.proof)?
            || replacement
                .map(|message| chat.covers(&message.proof))
                .transpose()?
                == Some(false)
        {
            return Ok(NoticeOutcome::Changed);
        }
        let changed = Cell::new(false);
        let saved = commit_installed(root, record, || {
            let allowed = current() && chat.current();
            changed.set(!allowed);
            allowed
        });
        match saved {
            Ok(record) => Ok(NoticeOutcome::Saved(record.resolved_reply()?)),
            Err(_) if changed.get() => Ok(NoticeOutcome::Changed),
            Err(error) => Err(io::Error::other(error).into()),
        }
    }
}

pub(in crate::chat_database::office_rooms) struct NoticeAudience<'a> {
    caller: &'a Caller,
    name: Vec<u16>,
    mode: AlertMode,
}

impl<'a> NoticeAudience<'a> {
    pub(in crate::chat_database::office_rooms) fn preferences(&self) -> (AlertMode, Vec<u16>) {
        (self.mode, self.name.clone())
    }

    pub(in crate::chat_database::office_rooms) fn observed(
        caller: &'a Caller,
        name: Vec<u16>,
        mode: AlertMode,
    ) -> Self {
        Self { caller, name, mode }
    }

    pub(in crate::chat_database::office_rooms) fn read(
        root: &Path,
        caller: &'a Caller,
        at: u64,
    ) -> Result<Self, Error> {
        if caller.owner().is_some() {
            return Err(Error::Refused("Unsupported notice company scope".into()));
        }
        let name = primary_agent_name(root, caller.employee(), caller.session())
            .map_err(io::Error::other)?
            .unwrap_or_else(|| caller.session().encode_utf16().take(8).collect());
        let mode = phone::effective(
            root,
            caller.employee(),
            i64::try_from(at).unwrap_or(i64::MAX),
        )
        .map_err(io::Error::other)?;
        Ok(Self::observed(caller, name, mode))
    }

    pub(in crate::chat_database::office_rooms) fn allows(
        &self,
        room: &AgentRoom,
        row: &Row,
    ) -> Result<bool, Error> {
        if !room.active() || !room.admits(self.caller, &room.id) {
            return Ok(false);
        }
        self.allows_joined(row, self.unique_name(room))
    }

    pub(in crate::chat_database::office_rooms) fn unique_name(&self, room: &AgentRoom) -> bool {
        self.mode != AlertMode::Ring && room.unique_name(self.caller, &self.name)
    }

    /// The caller has already admitted this room inside its committed snapshot.
    pub(in crate::chat_database::office_rooms) fn allows_joined(
        &self,
        row: &Row,
        unique: bool,
    ) -> Result<bool, Error> {
        self.alert(row, unique, None)
    }

    pub(in crate::chat_database::office_rooms) fn alert(
        &self,
        row: &Row,
        unique: bool,
        verified_owner: Option<bool>,
    ) -> Result<bool, Error> {
        if row.deleted() {
            return Ok(false);
        }
        let content = row.body();
        let to = recipients(content.get("to"))?;
        let view = Message {
            sender: sender(content.get("from"), row, verified_owner)?,
            to: to.as_deref(),
            text: match content.get("text") {
                Some(Value::String(units)) => MessageText::Utf16(units),
                _ => return Err(invalid()),
            },
            reply_author: None,
            deleted: false,
            poll: false,
        };
        let session = self.caller.session();
        Ok(chat_delivery::attention_recipient(&view, session)
            && chat_delivery::phone_decision(self.mode, Some(&view), session, &self.name, unique)
                .allows)
    }
}

fn recipients(value: Option<&Value>) -> Result<Option<Vec<String>>, Error> {
    match value {
        Some(Value::String(name)) if name.iter().copied().eq("all".encode_utf16()) => Ok(None),
        Some(Value::Array(values)) => values
            .iter()
            .map(|entry| {
                if let Value::String(id) = entry {
                    String::from_utf16(id).map_err(|_| invalid())
                } else {
                    Err(invalid())
                }
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        _ => Err(invalid()),
    }
}

fn sender<'a>(
    from: Option<&Value>,
    row: &'a Row,
    verified_owner: Option<bool>,
) -> Result<Sender<'a>, Error> {
    let Some(Value::Object(from)) = from else {
        return Err(invalid());
    };
    match text(from, "kind").as_deref() {
        Some("user") => Ok(Sender::User {
            verified_owner: verified_owner.unwrap_or_else(|| {
                matches!(
                    text(from, "mark").as_deref(),
                    Some("owner_typed" | "owner_spoken")
                )
            }),
        }),
        Some("system") => Ok(Sender::System),
        Some("bot") => Ok(Sender::Bot),
        Some("agent") => row.agent_session().map(Sender::Agent).ok_or_else(invalid),
        Some(_) => Ok(Sender::Other),
        None => Err(invalid()),
    }
}

fn invalid() -> Error {
    Error::Refused("Invalid notice source".into())
}
