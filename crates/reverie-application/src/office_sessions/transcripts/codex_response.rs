//! The Codex viewer projects admitted rollout messages without rewriting their text.
use super::{
    observations::{object, text},
    response_wire::{self, block_text, named, string, trim},
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_host::transcript_file::TranscriptFile;
use std::{collections::HashMap, io};

pub(super) fn read(file: TranscriptFile, full: bool) -> io::Result<Value> {
    let mut projection = Projection::new(full);
    response_wire::read_open(file, |line| projection.consume(line))?;
    Ok(projection.finish())
}

struct Projection {
    full: bool,
    latest: Vec<u16>,
    timestamp: Value,
    messages: Vec<Message>,
    event_prompts: HashMap<Vec<u16>, usize>,
}

#[derive(PartialEq, Eq)]
enum Kind {
    Assistant,
    EventPrompt,
    LegacyPrompt,
}

struct Message {
    kind: Kind,
    body: Vec<u16>,
    timestamp: Option<Value>,
}

impl Message {
    fn wire(self) -> Value {
        let mut row = Object::default();
        row.set(
            "role",
            string(if self.kind == Kind::Assistant {
                "assistant"
            } else {
                "user"
            }),
        );
        row.set("text", Value::String(self.body));
        if let Some(timestamp) = self.timestamp {
            row.set("timestamp", timestamp);
        }
        Value::Object(row)
    }
}

impl Projection {
    fn new(full: bool) -> Self {
        Self {
            full,
            latest: Vec::new(),
            timestamp: string(""),
            messages: Vec::new(),
            event_prompts: HashMap::new(),
        }
    }

    fn consume(&mut self, line: &str) {
        let Ok(Value::Object(entry)) = js_json::parse(line, 512) else {
            return;
        };
        let Some(payload) = object(entry.get("payload")) else {
            return;
        };
        let timestamp = entry.get("timestamp");
        if self.full && named(&entry, "type", "event_msg") && named(payload, "type", "user_message")
        {
            self.event_prompt(payload, timestamp);
            return;
        }
        if !named(&entry, "type", "response_item") || !named(payload, "type", "message") {
            return;
        }
        if named(payload, "role", "assistant") {
            self.assistant(payload, timestamp);
        } else if self.full && named(payload, "role", "user") {
            self.legacy_prompt(payload, timestamp);
        }
    }

    fn assistant(&mut self, payload: &Object, timestamp: Option<&Value>) {
        let body = block_text(payload.get("content"), &["output_text", "text"], &[10, 10]);
        if body.is_empty() {
            return;
        }
        if self.full {
            self.push(Kind::Assistant, body.clone(), timestamp);
        }
        self.latest = body;
        self.timestamp = response_wire::timestamp(timestamp);
    }

    fn event_prompt(&mut self, payload: &Object, timestamp: Option<&Value>) {
        let input = trim(text(payload.get("message")).unwrap_or_default());
        if injected(input) {
            return;
        }
        if !input.is_empty() {
            *self.event_prompts.entry(input.to_vec()).or_default() += 1;
        }
        let images =
            array_length(payload.get("images")) + array_length(payload.get("local_images"));
        let mut body = input.to_vec();
        if images > 0 {
            if !body.is_empty() {
                body.extend([10, 10]);
            }
            body.extend(format!("*[image ×{images}]*").encode_utf16());
        }
        if !body.is_empty() {
            self.push(Kind::EventPrompt, body, timestamp);
        }
    }

    fn legacy_prompt(&mut self, payload: &Object, timestamp: Option<&Value>) {
        let content = block_text(payload.get("content"), &["input_text", "text"], &[10, 10]);
        let body = trim(&content);
        if !body.is_empty() && !injected(body) {
            self.push(Kind::LegacyPrompt, body.to_vec(), timestamp);
        }
    }

    fn push(&mut self, kind: Kind, body: Vec<u16>, timestamp: Option<&Value>) {
        self.messages.push(Message {
            kind,
            body,
            timestamp: timestamp.cloned(),
        });
    }

    fn finish(mut self) -> Value {
        // Each event-backed input replaces one matching legacy row even when a
        // newer client resumed a rollout containing older unmatched prompts.
        let messages = self.full.then(|| {
            self.messages
                .into_iter()
                .filter(|message| retain_message(message, &mut self.event_prompts))
                .map(Message::wire)
                .collect()
        });
        response_wire::wire(self.latest, self.timestamp, messages)
    }
}

fn retain_message(message: &Message, event_prompts: &mut HashMap<Vec<u16>, usize>) -> bool {
    if message.kind != Kind::LegacyPrompt {
        return true;
    }
    let Some(remaining) = event_prompts
        .get_mut(&message.body)
        .filter(|count| **count > 0)
    else {
        return true;
    };
    *remaining -= 1;
    false
}

fn array_length(value: Option<&Value>) -> usize {
    match value {
        Some(Value::Array(items)) => items.len(),
        _ => 0,
    }
}

fn injected(body: &[u16]) -> bool {
    let prefix = String::from_utf16_lossy(&body[..body.len().min(40)]).to_ascii_lowercase();
    [
        "# agents.md instructions",
        "<environment_context",
        "<turn_aborted",
        "<codex_internal_context",
        "<recommended_plugins",
        "<user_instructions",
        "# options",
    ]
    .into_iter()
    .any(|marker| {
        prefix.strip_prefix(marker).is_some_and(|suffix| {
            suffix
                .bytes()
                .next()
                .is_none_or(|byte| !byte.is_ascii_alphanumeric() && byte != b'_')
        })
    })
}

#[cfg(test)]
mod tests;
