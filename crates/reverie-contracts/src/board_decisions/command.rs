use super::schema::{
    self, append_note, id, integer, leading, line, note, only, optional, options, required,
};
use super::{Problem, Result, parse_object, text};
use crate::js_json::{self, Object, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Add,
    Note,
    Choose,
    Clear,
}

impl Kind {
    fn parse(name: &str) -> Result<Self> {
        match name {
            "add" => Ok(Self::Add),
            "note" => Ok(Self::Note),
            "choose" => Ok(Self::Choose),
            "clear" => Ok(Self::Clear),
            _ => Err(Problem::field("body", "unknown decision operation")),
        }
    }

    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Add => &[
                "id",
                "text",
                "where",
                "options",
                "summary",
                "recommendation",
                "tradeoff",
                "ifRev",
            ],
            Self::Note => &["summary", "recommendation", "tradeoff", "options", "ifRev"],
            Self::Choose => &["option", "ifDecision", "ifRev"],
            Self::Clear => &["ifRev"],
        }
    }
}

pub struct Command {
    pub(super) kind: Kind,
    pub(super) input: Object,
}

impl Command {
    pub fn parse(operation: &str, wire: &str) -> Result<Self> {
        Self::for_kind(Kind::parse(operation)?, wire)
    }

    pub fn for_kind(kind: Kind, wire: &str) -> Result<Self> {
        let source = if wire == "null" {
            Object::default()
        } else {
            parse_object(wire, "body")?
        };
        let mut input = Object::default();
        match kind {
            Kind::Add => add(&source, &mut input)?,
            Kind::Note => edit_note(&source, &mut input)?,
            Kind::Choose => choice(&source, &mut input)?,
            Kind::Clear => {}
        }
        optional(&source, &mut input, "ifRev", |value| {
            integer(value, "ifRev")
        })?;
        only(&source, kind.fields(), "body")?;
        if kind == Kind::Note && input.len() == usize::from(input.get("ifRev").is_some()) {
            return Err(Problem::new(400, "Nothing to change"));
        }
        Ok(Self { kind, input })
    }

    /// The owner's answer to a decision, which nobody else gives.
    pub fn chooses(&self) -> bool {
        self.kind == Kind::Choose
    }

    pub fn creates(&self) -> bool {
        self.kind == Kind::Add
    }

    pub fn requested_id(&self) -> Option<String> {
        self.input
            .get("id")
            .and_then(text)
            .map(String::from_utf16_lossy)
    }

    pub fn chosen_option(&self) -> Option<String> {
        self.input
            .get("option")
            .and_then(text)
            .map(String::from_utf16_lossy)
    }

    pub fn expected_revision(&self) -> Option<u64> {
        match self.input.get("ifRev") {
            Some(Value::Number(revision)) => Some(*revision as u64),
            _ => None,
        }
    }

    pub fn requires_structured_writes(&self) -> bool {
        matches!(self.kind, Kind::Add | Kind::Choose) || self.input.get("options").is_some()
    }

    pub fn records_recommendation(&self) -> bool {
        matches!(self.input.get("recommendation"), Some(Value::Object(_)))
    }

    /// Resolve a recommendation against choices supplied in the same request.
    pub fn normalize_input_recommendation(&mut self) -> Result<()> {
        super::normalize_recommendation(&mut self.input)
    }

    pub(crate) fn action(&self) -> &'static str {
        match self.kind {
            Kind::Add => "board-decision-add",
            Kind::Note => "board-decision-note",
            Kind::Choose => "board-decision-choose",
            Kind::Clear => "board-decision-clear",
        }
    }

    pub(crate) fn audit_detail(&self, id: &str) -> Object {
        let mut detail = Object::default();
        detail.set("id", super::string(id));
        for (key, value) in self.input.entries() {
            let named = |name: &str| key.iter().copied().eq(name.encode_utf16());
            let keep = match self.kind {
                Kind::Add => named("text"),
                Kind::Note => !named("ifRev"),
                Kind::Choose => named("option"),
                Kind::Clear => false,
            };
            if keep {
                detail.insert(key.clone(), value.clone());
            }
        }
        detail
    }

    pub fn fields(&self) -> String {
        let mut output = String::new();
        js_json::stringify(&Value::Object(self.input.clone()), &mut output);
        output
    }
}

fn add(source: &Object, input: &mut Object) -> Result<()> {
    leading(source, input)?;
    optional(source, input, "id", id)?;
    input.set("options", options(required(source, "options", "options")?)?);
    append_note(input, note(source, true)?);
    Ok(())
}

fn edit_note(source: &Object, input: &mut Object) -> Result<()> {
    append_note(input, note(source, true)?);
    optional(source, input, "options", options)
}

fn choice(source: &Object, input: &mut Object) -> Result<()> {
    let value = required(source, "option", "option")?;
    input.set("option", line(value, "option", 1, 200)?);
    optional(source, input, "ifDecision", |value| {
        let key = text(value).ok_or_else(invalid_key)?;
        if key.len() != 64 || key.iter().any(|unit| !matches!(*unit, 48..=57 | 97..=102)) {
            return Err(invalid_key());
        }
        Ok(value.clone())
    })
}

fn invalid_key() -> Problem {
    Problem::field("ifDecision", "expected a lowercase SHA-256 key")
}

pub(super) fn clock(value: &Value) -> Result<Value> {
    schema::integer(value, "at").map_err(|_| Problem::invalid())
}
