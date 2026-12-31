use super::{blank, lines, string, trim};
use reverie_contracts::js_json::{Object, Value};
use std::mem;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Prompt,
    Response,
    Status,
    Tool,
}

impl Kind {
    fn message(self, body: Vec<u16>) -> Value {
        let (name, label) = match self {
            Self::Prompt => ("prompt", "Prompt"),
            Self::Response => ("response", "Response"),
            Self::Status => ("status", "Status"),
            Self::Tool => ("tool", "Tool"),
        };
        let mut row = Object::default();
        row.set("kind", string(name));
        row.set("label", string(label));
        row.set(
            "role",
            string(if self == Self::Prompt {
                "user"
            } else {
                "assistant"
            }),
        );
        row.set("text", Value::String(body));
        Value::Object(row)
    }
}

#[derive(Default)]
struct Text {
    units: Vec<u16>,
    paragraph: Option<usize>,
    blank_line: bool,
}

impl Text {
    fn wrapped(&self, text: &[u16]) -> bool {
        let Some(start) = self.paragraph else {
            return false;
        };
        if matches!(self.units.last().copied(), Some(46 | 33 | 63 | 58 | 59)) {
            return false;
        }
        matches!(text[0], 97..=122 | 40)
            || self.units.len() - start >= 72 && matches!(text[0], 65..=90 | 48..=57 | 34 | 39)
    }

    fn push(&mut self, kind: Kind, line: &[u16]) {
        let text = trim(line);
        if text.is_empty() {
            if kind != Kind::Status {
                self.blank_line = true;
                self.paragraph = None;
            }
            return;
        }
        let paragraph = matches!(kind, Kind::Prompt | Kind::Response)
            && !lines::indented(line, 4)
            && !lines::markdown(text);
        let join = paragraph && self.wrapped(text);
        let first = self.units.is_empty();
        if !first {
            self.units.push(if join { 32 } else { 10 });
            if self.blank_line {
                self.units.push(10);
            }
        }
        self.blank_line = false;
        if !join {
            self.paragraph = paragraph.then_some(self.units.len());
        }
        if kind == Kind::Tool && !first {
            let padding = line.iter().take_while(|&&v| blank(v)).count();
            self.units.extend_from_slice(&line[..padding]);
        }
        self.units.extend_from_slice(text);
    }
}

/// Keep only the current block and latest answer for a brief response.
pub(super) struct Blocks {
    kind: Option<Kind>,
    body: Text,
    latest: Vec<u16>,
    has_context: bool,
    messages: Option<Vec<Value>>,
}

impl Blocks {
    pub(super) fn new(full: bool) -> Self {
        Self {
            kind: None,
            body: Text::default(),
            latest: Vec::new(),
            has_context: false,
            messages: full.then(Vec::new),
        }
    }

    pub(super) fn kind(&self) -> Option<Kind> {
        self.kind
    }

    pub(super) fn push(&mut self, kind: Kind, line: &[u16]) {
        if self.kind != Some(kind) {
            self.flush();
            self.kind = Some(kind);
        }
        self.body.push(kind, line);
    }

    pub(super) fn flush(&mut self) {
        let Some(kind) = self.kind.take() else { return };
        let text = mem::take(&mut self.body).units;
        if text.is_empty() {
            return;
        }
        self.has_context = true;
        if let Some(messages) = &mut self.messages {
            if kind == Kind::Response {
                self.latest.clone_from(&text);
            }
            messages.push(kind.message(text));
        } else if kind == Kind::Response {
            self.latest = text;
        }
    }

    pub(super) fn finish(mut self) -> Object {
        self.flush();
        let mut response = Object::default();
        response.set("text", Value::String(self.latest));
        response.set("timestamp", string(""));
        response.set("hasContext", Value::Bool(self.has_context));
        if let Some(messages) = self.messages {
            response.set("messages", Value::Array(messages));
        }
        response
    }
}
