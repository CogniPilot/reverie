use super::super::Error;
use super::phone::Wake;
use crate::{chat_journal::truthy, owner_account::office_identity::message_owner};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::chat_window;
use serde_json::value::RawValue;
use std::{collections::HashMap, path::Path};

#[derive(Clone)]
pub(in crate::chat_database::office_rooms) struct Row {
    pub(in crate::chat_database::office_rooms) id: String,
    pub(in crate::chat_database::office_rooms) at: f64,
    payload: Object,
    digest: [u8; 32],
    agent: Option<String>,
    human: Option<String>,
    system: bool,
}

impl Row {
    pub(super) fn agent_session(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    pub(in crate::chat_database::office_rooms) fn body(&self) -> &Object {
        &self.payload
    }

    pub(in crate::chat_database::office_rooms) fn from_raw(
        room: &str,
        id: &str,
        stored_at: Option<f64>,
        raw: &str,
    ) -> Result<Self, Error> {
        let Ok(Value::Object(payload)) = js_json::parse(raw, 32) else {
            return Err(invalid());
        };
        Self::decode(room, id, stored_at, raw, payload)
    }

    pub(in crate::chat_database::office_rooms) fn from_history(
        room: &str,
        raw: &str,
    ) -> Result<Self, Error> {
        let Ok(Value::Object(payload)) = js_json::parse(raw, 32) else {
            return Err(invalid());
        };
        let id = text(&payload, "id").ok_or_else(invalid)?;
        Self::decode(room, &id, None, raw, payload)
    }

    fn decode(
        room: &str,
        id: &str,
        stored_at: Option<f64>,
        raw: &str,
        payload: Object,
    ) -> Result<Self, Error> {
        let Some(Value::Number(at)) = payload.get("at") else {
            return Err(invalid());
        };
        if !at.is_finite()
            || stored_at.is_some_and(|stored| stored != *at)
            || text(&payload, "id").as_deref() != Some(id)
            || text(&payload, "roomId").as_deref() != Some(room)
        {
            return Err(invalid());
        }
        let Some(Value::Object(from)) = payload.get("from") else {
            return Err(invalid());
        };
        let kind = text(from, "kind").ok_or_else(invalid)?;
        Ok(Self {
            id: id.to_owned(),
            at: *at,
            agent: (kind == "agent").then(|| text(from, "sessionId")).flatten(),
            human: matches!(kind.as_str(), "human" | "user")
                .then(|| text(from, "humanId"))
                .flatten(),
            system: kind == "system",
            payload,
            digest: super::super::proof::revision(raw),
        })
    }

    pub(in crate::chat_database::office_rooms) fn deleted(&self) -> bool {
        truthy(self.payload.get("deleted"))
    }

    pub(in crate::chat_database::office_rooms) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(in crate::chat_database::office_rooms) fn view(&self) -> chat_window::Message<'_> {
        use chat_window::Sender;
        let sender = if let Some(agent) = &self.agent {
            Sender::Agent(agent)
        } else if let Some(human) = &self.human {
            Sender::Person(human)
        } else if self.system {
            Sender::System
        } else {
            Sender::Other
        };
        chat_window::Message {
            id: &self.id,
            at: self.at,
            sender,
            deleted: self.deleted(),
        }
    }

    pub(super) fn render(
        &self,
        authority: &mut Authors<'_>,
        wake: Option<&Wake<'_>>,
    ) -> Result<Box<RawValue>, Error> {
        let Some(Value::Object(from)) = self.payload.get("from") else {
            return Err(invalid());
        };
        let mut author = copy(
            from,
            &[
                "kind",
                "sessionId",
                "employeeId",
                "humanId",
                "name",
                "icon",
                "mark",
                "access",
                "botId",
            ],
        );
        let owner = (authority.enabled || wake.is_some()) && authority.owner(from);
        author.set(
            "authenticatedOwner",
            Value::Bool(authority.enabled && owner),
        );
        let mut message = copy(
            &self.payload,
            &[
                "id",
                "roomId",
                "at",
                "text",
                "to",
                "replyTo",
                "alsoAnswers",
                "spoken",
                "voice",
                "edited",
                "pinned",
                "poll",
                "reactions",
            ],
        );
        message.set("from", Value::Object(author));
        message.set(
            "phoneWake",
            Value::Bool(wake.is_some_and(|wake| wake.allows(self, owner))),
        );
        if self.deleted() {
            message.set("deleted", Value::Bool(true));
            message.set("text", Value::String(Vec::new()));
        } else if let Some(Value::Array(files)) = self.payload.get("attachments") {
            let files = files
                .iter()
                .filter_map(|file| match file {
                    Value::Object(file) => Some(Value::Object(copy(
                        file,
                        &["id", "name", "size", "type", "linked"],
                    ))),
                    _ => None,
                })
                .collect();
            message.set("attachments", Value::Array(files));
        }
        if !matches!(message.get("text"), Some(Value::String(_))) {
            return Err(invalid());
        }
        raw(&Value::Object(message))
    }
}

pub(in crate::chat_database::office_rooms) struct Authors<'a> {
    root: &'a Path,
    enabled: bool,
    observed: HashMap<Option<String>, bool>,
}

impl<'a> Authors<'a> {
    pub(in crate::chat_database::office_rooms) fn new(root: &'a Path, enabled: bool) -> Self {
        Self {
            root,
            enabled,
            observed: HashMap::new(),
        }
    }

    pub(in crate::chat_database::office_rooms) fn owner(&mut self, from: &Object) -> bool {
        if text(from, "kind").as_deref() != Some("user")
            || !matches!(
                text(from, "mark").as_deref(),
                Some("owner_typed" | "owner_spoken")
            )
        {
            return false;
        }
        let id = text(from, "humanId");
        if from.get("humanId").is_some() && id.is_none() {
            return false;
        }
        let value = self
            .observed
            .entry(id.clone())
            .or_insert_with(|| message_owner(self.root, id.as_deref()));
        *value
    }
}

fn copy(fields: &Object, names: &[&str]) -> Object {
    let mut result = Object::default();
    for &name in names {
        if let Some(value) = fields.get(name) {
            result.set(name, value.clone());
        }
    }
    result
}

pub(in crate::chat_database::office_rooms) fn text(value: &Object, key: &str) -> Option<String> {
    let Value::String(units) = value.get(key)? else {
        return None;
    };
    String::from_utf16(units).ok()
}

fn raw(value: &Value) -> Result<Box<RawValue>, Error> {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    Ok(RawValue::from_string(wire)?)
}

pub(super) fn name(units: &[u16]) -> Result<Box<RawValue>, Error> {
    raw(&Value::String(units.to_vec()))
}

pub(super) fn is_string(raw: &RawValue) -> bool {
    matches!(js_json::parse(raw.get(), 1), Ok(Value::String(_)))
}

fn invalid() -> Error {
    Error::Refused("Invalid Office chat message".into())
}
