//! Existing Board decision keys and the transitions that consume them.
mod command;
pub(crate) mod schema;
pub use command::{Command, Kind};

use crate::js_json::{self, Object, Value};
use command::clock;
use reverie_core::chat_message::lowercase;
use schema::canonical;
use sha2::{Digest, Sha256};

const MAX_DECISIONS: usize = 500;

#[derive(Debug, PartialEq, Eq)]
pub struct Problem {
    pub status: u16,
    pub message: String,
}

type Result<T> = std::result::Result<T, Problem>;

impl Problem {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn field(field: &str, message: &str) -> Self {
        Self::new(400, format!("{field}: {message}"))
    }

    fn invalid() -> Self {
        Self::new(503, "The committed Board decision is unavailable")
    }
}

pub(crate) struct Actor {
    verified_owner: bool,
    id: Vec<u16>,
    at: Value,
    by: Value,
    name: Value,
}

pub(crate) struct Change {
    pub(crate) index: Option<usize>,
    pub(crate) item: Object,
}

impl Actor {
    /// The actor of a change the native service authenticated itself.
    pub(crate) fn new(verified_owner: bool, id: &str, by: &str, name: &[u16], at: u64) -> Self {
        Self {
            verified_owner,
            id: id.encode_utf16().collect(),
            at: Value::Number(at as f64),
            by: string(by),
            name: Value::String(name.to_vec()),
        }
    }

    pub(crate) fn parse(wire: &str) -> Result<Self> {
        let input = parse_object(wire, "caller").map_err(|_| Problem::invalid())?;
        let (
            Some(Value::Bool(verified_owner)),
            Some(Value::String(id)),
            Some(Value::String(by)),
            Some(Value::String(name)),
            Some(at),
        ) = (
            input.get("verifiedOwner"),
            input.get("id"),
            input.get("by"),
            input.get("name"),
            input.get("at"),
        )
        else {
            return Err(Problem::invalid());
        };
        Ok(Self {
            verified_owner: *verified_owner,
            id: id.clone(),
            at: clock(at)?,
            by: Value::String(by.clone()),
            name: Value::String(name.clone()),
        })
    }
}

impl Command {
    /// Apply to the currently selected revision. The caller still has to
    /// authorize and audit the mutation before publishing that revision.
    pub fn apply(&self, decisions: &str, actor: &str) -> Result<String> {
        let actor = Actor::parse(actor)?;
        self.admit(&actor)?;
        let cards = parse_cards(decisions)?;
        let change = self.change(&cards, &actor)?;
        Ok(changed(change.index, change.item))
    }

    pub(crate) fn apply_as(&self, cards: &[Value], actor: &Actor) -> Result<Change> {
        self.admit(actor)?;
        self.change(cards, actor)
    }

    fn admit(&self, actor: &Actor) -> Result<()> {
        if self.kind == Kind::Choose && !actor.verified_owner {
            return Err(Problem::new(
                403,
                "Only the verified owner may choose a decision option",
            ));
        }
        Ok(())
    }

    fn change(&self, cards: &[Value], actor: &Actor) -> Result<Change> {
        let current = locate(cards, &actor.id);
        if self.kind == Kind::Add {
            return self.create(cards.len(), current.is_some(), actor);
        }
        let (index, card) = current.ok_or_else(|| {
            Problem::new(
                404,
                format!("No decision {}", String::from_utf16_lossy(&actor.id)),
            )
        })?;
        let mut card = card.clone();
        match self.kind {
            Kind::Note => self.annotate(&mut card, actor)?,
            Kind::Choose => self.choose(&mut card, actor)?,
            Kind::Clear => clear(&mut card, actor)?,
            Kind::Add => return Err(Problem::invalid()),
        }
        Ok(Change {
            index: Some(index),
            item: card,
        })
    }

    fn create(&self, count: usize, exists: bool, actor: &Actor) -> Result<Change> {
        if exists {
            return Err(Problem::new(
                409,
                format!("Decision {} exists", String::from_utf16_lossy(&actor.id)),
            ));
        }
        if count >= MAX_DECISIONS {
            return Err(Problem::new(
                409,
                "The board is full at decisions; nothing was written",
            ));
        }
        let mut card = Object::default();
        card.set("id", schema::id(&Value::String(actor.id.clone()))?);
        schema::leading(&self.input, &mut card)?;
        card.set(
            "options",
            self.input
                .get("options")
                .ok_or_else(Problem::invalid)?
                .clone(),
        );
        card.set("at", actor.at.clone());
        apply_note(&mut card, &self.input, actor);
        normalize_recommendation(&mut card)?;
        Ok(Change {
            index: None,
            item: card,
        })
    }

    fn annotate(&self, card: &mut Object, actor: &Actor) -> Result<()> {
        if let Some(options) = self.input.get("options") {
            if cleared(card) {
                return Err(Problem::new(
                    409,
                    "A decided or dismissed card cannot change its options",
                ));
            }
            card.set("options", options.clone());
        }
        apply_note(card, &self.input, actor);
        normalize_recommendation(card)
    }

    fn choose(&self, card: &mut Object, actor: &Actor) -> Result<()> {
        if cleared(card) {
            return Err(Problem::new(
                409,
                "This decision is already decided or dismissed",
            ));
        }
        if let Some(expected) = self.input.get("ifDecision").and_then(text)
            && expected.iter().copied().ne(key(card)?.encode_utf16())
        {
            return Err(Problem::new(
                409,
                "This decision changed. Review the updated card before choosing.",
            ));
        }
        let chosen = self.input.get("option").ok_or_else(Problem::invalid)?;
        if !matches!(card.get("options"), Some(Value::Array(options)) if options.contains(chosen)) {
            return Err(Problem::new(
                400,
                "Choose one of the options provided by the author",
            ));
        }
        card.set("chosen", chosen.clone());
        close(card, actor);
        Ok(())
    }
}

pub fn keys(wire: &str) -> Result<String> {
    Ok(encode(&key_fields(&parse_cards(wire)?)?))
}

pub(crate) fn key_fields(cards: &[Value]) -> Result<Value> {
    let mut keys = Object::default();
    for card in cards {
        let card = as_object(card).ok_or_else(Problem::invalid)?;
        if cleared(card) {
            continue;
        }
        let id = card.get("id").and_then(text).ok_or_else(Problem::invalid)?;
        keys.insert(id.to_vec(), string(&key(card)?));
    }
    Ok(Value::Object(keys))
}

/// Project one saved decision and, for the owner, the key that fences its answer.
pub fn exact(wire: &str, id: &str, revision: f64, owner: bool) -> Result<String> {
    exact_cards(&parse_cards(wire)?, id, revision, owner)
}

pub(crate) fn exact_cards(cards: &[Value], id: &str, revision: f64, owner: bool) -> Result<String> {
    schema::id(&string(id))?;
    let id_units: Vec<_> = id.encode_utf16().collect();
    let (_, card) =
        locate(cards, &id_units).ok_or_else(|| Problem::new(404, format!("No decision {id}")))?;
    let mut data = Object::default();
    data.set("rev", clock(&Value::Number(revision))?);
    data.set("item", Value::Object(card.clone()));
    if owner && !cleared(card) {
        data.set("decisionKey", string(&key(card)?));
    }
    Ok(encode(&Value::Object(data)))
}

pub(crate) fn apply_note(card: &mut Object, note: &Object, actor: &Actor) {
    for key in ["summary", "tradeoff"] {
        match note.get(key) {
            Some(Value::Null) => {
                card.remove_named(key);
            }
            Some(Value::String(value)) if value.is_empty() => {
                card.remove_named(key);
            }
            Some(value) => card.set(key, value.clone()),
            None => {}
        }
    }
    match note.get("recommendation") {
        Some(Value::Null) => {
            card.remove_named("recommendation");
        }
        Some(Value::Object(raw)) => {
            let mut recommendation = raw.clone();
            let requested = raw.get("by").filter(|value| {
                actor.verified_owner && text(value).is_some_and(|value| !value.is_empty())
            });
            recommendation.set("by", requested.unwrap_or(&actor.name).clone());
            card.set("recommendation", Value::Object(recommendation));
        }
        _ => {}
    }
}

impl Actor {
    pub(crate) fn stamp(&self, note: &mut Object) {
        note.set("updatedAt", self.at.clone());
        note.set("updatedBy", self.by.clone());
    }
}

fn normalize_recommendation(card: &mut Object) -> Result<()> {
    let (Some(Value::Array(options)), Some(Value::Object(recommendation))) =
        (card.get("options"), card.get("recommendation"))
    else {
        return Ok(());
    };
    let choice = recommendation
        .get("option")
        .and_then(text)
        .ok_or_else(Problem::invalid)?;
    let folded = lowercase(choice);
    let actual = options
        .iter()
        .find(|option| text(option).is_some_and(|option| lowercase(option) == folded))
        .ok_or_else(|| Problem::new(400, "Recommendation must name one of the decision options"))?;
    let mut recommendation = recommendation.clone();
    recommendation.set("option", actual.clone());
    card.set("recommendation", Value::Object(recommendation));
    Ok(())
}

fn close(card: &mut Object, actor: &Actor) {
    card.set("clearedAt", actor.at.clone());
    card.set("clearedBy", actor.by.clone());
}

fn clear(card: &mut Object, actor: &Actor) -> Result<()> {
    if cleared(card) {
        return Err(Problem::new(
            409,
            format!("{} is already cleared", String::from_utf16_lossy(&actor.id)),
        ));
    }
    close(card, actor);
    Ok(())
}

fn cleared(card: &Object) -> bool {
    matches!(card.get("clearedAt"), Some(Value::Number(at)) if *at != 0.0)
}

fn locate<'a>(cards: &'a [Value], id: &[u16]) -> Option<(usize, &'a Object)> {
    cards
        .iter()
        .enumerate()
        .filter_map(|(index, value)| Some((index, as_object(value)?)))
        .find(|(_, card)| card.get("id").and_then(text) == Some(id))
}

fn key(card: &Object) -> Result<String> {
    let canonical = encode(&Value::Object(canonical(card)?));
    Ok(crate::digest::hex(
        &Sha256::digest(canonical.as_bytes()).into(),
    ))
}

fn changed(index: Option<usize>, card: Object) -> String {
    let mut out = Object::default();
    out.set(
        "index",
        index.map_or(Value::Null, |index| Value::Number(index as f64)),
    );
    out.set("item", Value::Object(card));
    encode(&Value::Object(out))
}

fn parse_cards(value: &str) -> Result<Vec<Value>> {
    let Value::Array(cards) = js_json::parse(value, 8).map_err(|_| Problem::invalid())? else {
        return Err(Problem::invalid());
    };
    if cards.len() > MAX_DECISIONS {
        return Err(Problem::invalid());
    }
    Ok(cards)
}

fn parse_object(value: &str, field: &str) -> Result<Object> {
    match js_json::parse(value, 8) {
        Ok(Value::Object(value)) => Ok(value),
        _ => Err(Problem::field(field, "expected an object")),
    }
}

fn encode(value: &Value) -> String {
    let mut encoded = String::new();
    js_json::stringify(value, &mut encoded);
    encoded
}

fn as_object(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(value) => Some(value),
        _ => None,
    }
}

fn text(value: &Value) -> Option<&[u16]> {
    match value {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

#[cfg(test)]
mod tests;
