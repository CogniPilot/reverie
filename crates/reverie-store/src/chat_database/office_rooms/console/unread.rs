//! What the primary owner has not seen in a room, counted as the console counts it.
use super::super::{Error, pages::Row, post::text};
use crate::owner_account::office_identity::primary_profile;
use reverie_contracts::js_json::Value;
use reverie_core::{
    chat_message::trim,
    mentions::{Matcher, MessageText},
};
use serde_json::value::RawValue;
use std::path::Path;

const OWNER: &str = "owner";
const USER: &str = "user";

/// The words that name the owner or the whole room in a message.
pub(super) struct OwnerNames {
    matchers: Vec<Matcher>,
    name: Option<Vec<u16>>,
}

impl OwnerNames {
    /// The owner's own name is the one set in the company settings.
    pub(super) fn read(root: &Path) -> Self {
        let name = primary_profile(root)
            .ok()
            .and_then(|profile| profile.name)
            .map(|name| trim(&name).to_vec())
            .filter(|name| !name.is_empty());
        let fixed = [USER, OWNER, "everyone"].map(|word| word.encode_utf16().collect::<Vec<_>>());
        Self {
            matchers: fixed
                .iter()
                .chain(&name)
                .map(|word| Matcher::new(word, false))
                .collect(),
            name,
        }
    }

    /// The names the chat app counts as a mention of the owner.
    pub(super) fn listed(&self) -> Result<Vec<Box<RawValue>>, Error> {
        self.name
            .iter()
            .map(|name| {
                let mut wire = String::new();
                reverie_contracts::js_json::quote(&mut wire, name);
                Ok(RawValue::from_string(wire)?)
            })
            .collect()
    }

    fn mentioned(&self, body: &[u16]) -> bool {
        self.matchers
            .iter()
            .any(|matcher| matcher.mentions(MessageText::Utf16(body)))
    }
}

#[derive(Default)]
pub(super) struct Unread {
    pub(super) unread: usize,
    pub(super) mentions: usize,
}

impl Unread {
    /// Count messages after the read cursor that someone other than the owner wrote.
    /// Every one of them is a mention in the owner's own direct conversation.
    pub(super) fn count<'a>(
        rows: impl Iterator<Item = &'a Row>,
        personal: bool,
        names: &OwnerNames,
    ) -> Self {
        let mut counted = Self::default();
        for row in rows.filter(|row| !row.deleted() && from_another(row)) {
            counted.unread += 1;
            if personal || names_owner(row, names) {
                counted.mentions += 1;
            }
        }
        counted
    }
}

/// An agent, or a person other than the primary owner. System lines never count.
fn from_another(row: &Row) -> bool {
    let Some(Value::Object(from)) = row.body().get("from") else {
        return false;
    };
    let kind = from.get("kind");
    if kind == Some(&text("agent")) {
        return true;
    }
    if kind != Some(&text(USER)) && kind != Some(&text("human")) {
        return false;
    }
    match from.get("humanId") {
        Some(Value::String(id)) if !id.is_empty() => {
            *id != OWNER.encode_utf16().collect::<Vec<_>>()
        }
        _ => false,
    }
}

/// A message addressed to the owner, or a room-wide one that names them or everyone.
fn names_owner(row: &Row, names: &OwnerNames) -> bool {
    match row.body().get("to") {
        Some(Value::Array(recipients)) => recipients.contains(&text(USER)),
        Some(to) if *to == text("all") => match row.body().get("text") {
            Some(Value::String(body)) => names.mentioned(body),
            _ => false,
        },
        _ => false,
    }
}
