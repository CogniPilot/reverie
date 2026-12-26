//! The Claude response viewer reads one admitted transcript snapshot.
use super::{
    observations::{equals, object, text},
    response_wire::{self, block_text, named, string, trim},
};
use reverie_contracts::js_json::{self, Object, Value};
use std::{collections::HashSet, io, path::Path};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Context {
    Latest,
    Turn,
    Full,
}

pub fn read(path: &Path, context: Context) -> io::Result<Value> {
    let mut projection = Projection::new(context);
    response_wire::read(path, |line| projection.consume(line))?;
    Ok(projection.finish())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    User,
    Assistant,
}

struct Card {
    role: Role,
    body: Vec<u16>,
    timestamp: Option<Value>,
    turn: usize,
    queued: bool,
}

impl Card {
    fn wire(self) -> Value {
        let (kind, label, role) = match self.role {
            Role::User => ("prompt", "Prompt", "user"),
            Role::Assistant => ("response", "Response", "assistant"),
        };
        let mut entry = Object::default();
        entry.set("kind", string(kind));
        entry.set("label", string(label));
        entry.set("role", string(role));
        entry.set("text", Value::String(self.body));
        if let Some(timestamp) = self.timestamp {
            entry.set("timestamp", timestamp);
        }
        entry.set("turn", Value::Number(self.turn as f64));
        if self.queued {
            entry.set("queued", Value::Bool(true));
        }
        Value::Object(entry)
    }
}

struct Projection {
    context: Context,
    latest: Vec<u16>,
    timestamp: Value,
    cards: Vec<Card>,
    user_fragments: HashSet<Vec<u16>>,
    assistant_fragments: HashSet<Vec<u16>>,
    last_role: Option<Role>,
    turn: usize,
}

impl Projection {
    fn new(context: Context) -> Self {
        Self {
            context,
            latest: Vec::new(),
            timestamp: string(""),
            cards: Vec::new(),
            user_fragments: HashSet::new(),
            assistant_fragments: HashSet::new(),
            last_role: None,
            turn: 0,
        }
    }

    fn consume(&mut self, line: &str) {
        let Ok(Value::Object(entry)) = js_json::parse(line, 512) else {
            return;
        };
        if entry.get("isSidechain").is_some_and(js_json::truthy) {
            return;
        }
        let kind = text(entry.get("type")).unwrap_or_default();
        if equals(kind, "assistant") {
            self.assistant(content(&entry, &[10, 10]), entry.get("timestamp"));
            return;
        }
        if self.context == Context::Latest {
            return;
        }
        if equals(kind, "user") {
            self.user(
                content(&entry, &[10]),
                &entry,
                entry.get("timestamp"),
                false,
            );
        } else if equals(kind, "attachment") {
            self.attachment(&entry);
        }
    }

    fn attachment(&mut self, entry: &Object) {
        let Some(queued) = object(entry.get("attachment")).filter(|queued| {
            named(queued, "type", "queued_command") && named(queued, "commandMode", "prompt")
        }) else {
            return;
        };
        if !object(queued.get("origin")).is_some_and(|origin| named(origin, "kind", "human")) {
            return;
        }
        let prompt = text(queued.get("prompt")).unwrap_or_default().to_vec();
        let timestamp = queued
            .get("timestamp")
            .filter(|value| js_json::truthy(value))
            .or_else(|| entry.get("timestamp"));
        self.user(prompt, entry, timestamp, true);
    }

    fn user(&mut self, body: Vec<u16>, entry: &Object, timestamp: Option<&Value>, queued: bool) {
        let body = trim(&body);
        if body.is_empty() || synthetic(entry, body) || !self.user_fragments.insert(body.to_vec()) {
            return;
        }
        if self.last_role != Some(Role::User) {
            self.turn += 1;
        }
        self.last_role = Some(Role::User);
        self.assistant_fragments.clear();
        if self.context == Context::Full {
            self.cards.push(Card {
                role: Role::User,
                body: body.to_vec(),
                timestamp: timestamp.cloned(),
                turn: self.turn,
                queued,
            });
        }
    }

    fn assistant(&mut self, body: Vec<u16>, timestamp: Option<&Value>) {
        let body = trim(&body);
        if body.is_empty() {
            return;
        }
        self.latest = body.to_vec();
        self.timestamp = response_wire::timestamp(timestamp);
        if self.context == Context::Latest || !self.assistant_fragments.insert(body.to_vec()) {
            return;
        }
        self.user_fragments.clear();
        self.last_role = Some(Role::Assistant);
        if self.context == Context::Turn
            && self.cards.last().is_some_and(|card| card.turn != self.turn)
        {
            self.cards.clear();
        }
        self.cards.push(Card {
            role: Role::Assistant,
            body: body.to_vec(),
            timestamp: timestamp.cloned(),
            turn: self.turn,
            queued: false,
        });
    }

    fn finish(self) -> Value {
        let messages = (self.context != Context::Latest)
            .then(|| self.cards.into_iter().map(Card::wire).collect());
        response_wire::wire(self.latest, self.timestamp, messages)
    }
}

fn content(entry: &Object, separator: &[u16]) -> Vec<u16> {
    let content = object(entry.get("message")).and_then(|message| message.get("content"));
    block_text(content, &["text"], separator)
}

fn synthetic(entry: &Object, body: &[u16]) -> bool {
    if ["isMeta", "isCompactSummary"]
        .into_iter()
        .any(|key| entry.get(key).is_some_and(js_json::truthy))
    {
        return true;
    }
    let prefix = String::from_utf16_lossy(&body[..body.len().min(40)]).to_ascii_lowercase();
    let names = [
        "<local-command",
        "<command-name>",
        "<task-notification>",
        "<system-reminder>",
        "another claude session sent a message:",
        "base directory for this skill:",
    ];
    names.into_iter().any(|name| prefix.starts_with(name))
        || prefix
            .strip_prefix("<teammate-message")
            .is_some_and(|suffix| {
                suffix
                    .bytes()
                    .next()
                    .is_none_or(|byte| !byte.is_ascii_alphanumeric() && byte != b'_')
            })
}

#[cfg(test)]
mod tests;
