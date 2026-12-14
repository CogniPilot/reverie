use super::schema::{
    self, append_note, id, integer, leading, line, note, only, optional, options, required,
};
use super::{Problem, Result, parse_object, text};
use crate::js_json::{self, Object, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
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
        let kind = Kind::parse(operation)?;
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
