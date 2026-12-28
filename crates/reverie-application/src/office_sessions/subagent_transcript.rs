//! Decode live transcript records before they cross the console boundary.
//! An entry carries data only. The pending read supplies its identity at publication.
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::{
    chat_message::trim,
    subagent_sources::{AgentRow, ReadClaim, SubagentSources, description::prompt_title},
};

type Text = Vec<u16>;
const MESSAGE_UNITS: usize = 500;
const INPUT_UNITS: usize = 100;

#[derive(Default)]
pub struct Entry {
    timestamp: Option<Text>,
    model: Option<Text>,
    input: Option<f64>,
    output: Option<f64>,
    opening_title: Option<Text>,
    blocks: Vec<Block>,
}

pub struct Publication {
    pub agent: Text,
    pub session: Text,
    pub timestamp: Option<Text>,
    pub update: Option<AgentRow>,
    pub opening_title: Option<Text>,
    pub events: Vec<Event>,
}

struct Block {
    body: String,
    kind: Kind,
}

enum Kind {
    Message,
    Progress,
    Call { id: Option<Text>, name: Text },
    Result(Text),
}

pub struct Event {
    pub event: &'static str,
    pub body: String,
    pub tool: Option<Text>,
}

impl Entry {
    /// Complete non-event JSON records still advance the roster's entry count.
    pub fn parse(line: &str) -> Option<Self> {
        let Value::Object(mut record) = js_json::parse(line, 512).ok()? else {
            return Some(Self::default());
        };
        let kind = text(&record, "type").map(String::from_utf16_lossy);
        let mut entry = Self {
            timestamp: text(&record, "timestamp").map(<[u16]>::to_vec),
            ..Self::default()
        };
        if let Some(Value::Object(message)) = record.get("message") {
            if let Some(Value::Object(usage)) = message.get("usage") {
                entry.input = amount(usage.get("input_tokens"));
                entry.output = amount(usage.get("output_tokens"));
            }
            if kind.as_deref() == Some("assistant") {
                entry.model = text(message, "model").map(<[u16]>::to_vec);
            }
        }
        match kind.as_deref() {
            Some("progress") => {
                if let Some(Value::Object(data)) = record.remove_named("data")
                    && let Some(block) = progress(&data)
                {
                    entry.blocks.push(block);
                }
            }
            Some(role @ ("user" | "assistant")) => {
                if let Some(Value::Object(mut message)) = record.remove_named("message") {
                    entry.content(role, message.remove_named("content"));
                }
            }
            _ => {}
        }
        Some(entry)
    }

    fn content(&mut self, role: &str, content: Option<Value>) {
        match content {
            Some(Value::String(value)) => self.message(role, &value, true),
            Some(Value::Array(items)) => self.blocks(role, items),
            _ => {}
        }
    }

    fn blocks(&mut self, role: &str, items: Vec<Value>) {
        for (index, item) in items.into_iter().enumerate() {
            if let Value::Object(block) = item {
                self.block(role, block, index == 0);
            }
        }
    }

    fn block(&mut self, role: &str, mut block: Object, first: bool) {
        match text(&block, "type")
            .map(String::from_utf16_lossy)
            .as_deref()
        {
            Some("text") => {
                if let Some(value) = text(&block, "text") {
                    self.message(role, value, first);
                }
            }
            Some("tool_use") if role == "assistant" => self.blocks.extend(call(&mut block)),
            Some("tool_result") => self.blocks.extend(result(&block)),
            _ => {}
        }
    }

    fn message(&mut self, role: &str, value: &[u16], first: bool) {
        let value = trim(value);
        if value.is_empty() {
            return;
        }
        if role == "user" {
            // A tool result has no prompt. It must never trigger a second file read
            // that could let the next tool call overtake its reply.
            if first {
                // Keep the full prompt off the console thread. Message previews
                // still use the original text and their independent limit.
                self.opening_title = Some(prompt_title(value));
            }
            if value.len() >= MESSAGE_UNITS {
                return;
            }
        }
        let mut body = Object::default();
        body.set("role", Value::String(role.encode_utf16().collect()));
        body.set(
            "text",
            Value::String(value[..value.len().min(MESSAGE_UNITS)].to_vec()),
        );
        self.blocks.push(Block::new(Kind::Message, body));
    }

    /// Bind the untrusted wire record to the reader exactly once. Update the
    /// roster and consume tool links in transcript order, before notifying JS.
    pub fn publish(
        self,
        sources: &mut SubagentSources,
        claim: &ReadClaim,
        now: f64,
    ) -> Option<Publication> {
        let source = claim.current(sources)?;
        let agent = source.agent.clone();
        let session = source.session.clone();
        let generation = source.generation;
        let row = sources.agent_current_mut(&agent, generation)?;
        let changed = self.model.is_some_and(|model| row.observe_model(model));
        row.observe_usage(self.input, self.output);
        row.count_entry();
        let opening_title = self
            .opening_title
            .filter(|_| row.info.description.is_none());
        for block in &self.blocks {
            if matches!(&block.kind, Kind::Call { .. }) {
                row.count_tool_call();
            }
        }
        let update = changed.then(|| row.clone());
        let events = self
            .blocks
            .into_iter()
            .map(|block| block.publish(sources, claim.path(), generation, now))
            .collect();
        Some(Publication {
            agent,
            session,
            timestamp: self.timestamp,
            update,
            opening_title,
            events,
        })
    }
}

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a [u16]> {
    match object.get(key)? {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn identifier(object: &Object, key: &str) -> Option<Text> {
    text(object, key)
        .filter(|id| !id.is_empty())
        .map(<[u16]>::to_vec)
}

fn amount(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) if n.is_finite() && *n >= 0.0 => Some(*n),
        _ => None,
    }
}

fn progress(data: &Object) -> Option<Block> {
    let mut body = Object::default();
    body.set("progressType", Value::String(identifier(data, "type")?));
    for key in ["query", "hookEvent"] {
        if let Some(value) = text(data, key) {
            body.set(key, Value::String(value.to_vec()));
        }
    }
    if let Some(count) = amount(data.get("resultCount")) {
        body.set("resultCount", Value::Number(count));
    }
    if let Some(name) = identifier(data, "hookName").or_else(|| {
        let mut event = identifier(data, "hookEvent")?;
        event.push(u16::from(b':'));
        event.extend(identifier(data, "tool_name")?);
        Some(event)
    }) {
        body.set("hookName", Value::String(name));
    }
    Some(Block::new(Kind::Progress, body))
}

fn call(block: &mut Object) -> Option<Block> {
    let name = identifier(block, "name")?;
    let id = identifier(block, "id");
    let mut body = Object::default();
    body.set("tool", Value::String(name.clone()));
    if let Some(id) = &id {
        body.set("toolUseId", Value::String(id.clone()));
    }
    let input = match block.remove_named("input") {
        Some(Value::Object(fields)) => fields,
        _ => Object::default(),
    };
    let mut preview = Object::default();
    for (key, field) in input.entries() {
        let snippet = match field {
            Value::String(value) if value.len() > INPUT_UNITS => {
                let mut shown = value[..INPUT_UNITS].to_vec();
                shown.extend("...".encode_utf16());
                Value::String(shown)
            }
            _ => field.clone(),
        };
        preview.insert(key.clone(), snippet);
    }
    body.set("input", Value::Object(preview));
    body.set("fullInput", Value::Object(input));
    Some(Block::new(Kind::Call { id, name }, body))
}

#[derive(Default)]
struct ResultPreview {
    units: usize,
    preview: Text,
}

impl ResultPreview {
    fn push(&mut self, value: &[u16]) {
        self.units += value.len();
        let room = MESSAGE_UNITS - self.preview.len();
        self.preview
            .extend_from_slice(&value[..room.min(value.len())]);
    }

    fn line(&mut self, value: &[u16]) {
        if self.units != 0 {
            self.push(&[u16::from(b'\n')]);
        }
        self.push(value);
    }

    fn read(&mut self, content: Option<&Value>) {
        match content {
            Some(Value::String(value)) => self.push(value),
            Some(Value::Array(items)) => {
                for value in items.iter().filter_map(result_text) {
                    self.line(value);
                }
            }
            _ => {}
        }
    }
}

fn result_text(item: &Value) -> Option<&[u16]> {
    let Value::Object(block) = item else {
        return None;
    };
    if !text(block, "type")?
        .iter()
        .copied()
        .eq("text".encode_utf16())
    {
        return None;
    }
    text(block, "text").filter(|value| !value.is_empty())
}

fn result(block: &Object) -> Option<Block> {
    let id = identifier(block, "tool_use_id")?;
    let mut content = ResultPreview::default();
    content.read(block.get("content"));
    let mut body = Object::default();
    body.set("toolUseId", Value::String(id.clone()));
    body.set("preview", Value::String(content.preview));
    body.set("contentLength", Value::Number(content.units as f64));
    body.set(
        "isError",
        Value::Bool(block.get("is_error") == Some(&Value::Bool(true))),
    );
    Some(Block::new(Kind::Result(id), body))
}

impl Block {
    fn new(kind: Kind, body: Object) -> Self {
        let mut wire = String::new();
        js_json::stringify(&Value::Object(body), &mut wire);
        Self { kind, body: wire }
    }

    fn publish(
        self,
        sources: &mut SubagentSources,
        path: &[u16],
        generation: u32,
        now: f64,
    ) -> Event {
        let mut tool = None;
        let event = match self.kind {
            Kind::Message => "subagent:message",
            Kind::Progress => "subagent:progress",
            Kind::Call { id, name } => {
                if let Some(id) = id {
                    sources.record_tool_call(path, generation, id, name, now);
                }
                "subagent:tool_call"
            }
            Kind::Result(id) => {
                tool = sources.take_tool_call(path, generation, &id);
                "subagent:tool_result"
            }
        };
        Event {
            event,
            body: self.body,
            tool,
        }
    }
}

#[cfg(test)]
mod tests;
