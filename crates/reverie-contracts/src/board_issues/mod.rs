//! Read a committed Board revision using the caller's scoped roster observations.
mod assignments;
mod owners;
pub(crate) mod projection;
mod query;
#[cfg(test)]
mod tests;

use crate::js_json::{self, Object, Value};
pub use assignments::Doing;
use owners::{Roster, raw_owner};
use query::Query;
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

type Units = Vec<u16>;
const MAX_ISSUES: usize = 4_000;
pub const ISSUE_STATUSES: [&str; 6] = ["triage", "todo", "doing", "blocked", "done", "wontdo"];

#[derive(Debug, PartialEq, Eq)]
pub struct BoardError {
    pub status: u16,
    pub message: String,
}

impl BoardError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub fn unavailable() -> Self {
        Self::new(503, "The committed Board is unavailable")
    }
}

#[derive(Default)]
pub struct Snapshot {
    rev: u64,
    cards: Vec<Value>,
    ids: HashMap<Units, usize>,
    milestones: Vec<Units>,
    assignments: OnceLock<assignments::Index>,
}

impl Snapshot {
    /// Accept a snapshot from the Board's canonical writer after schema validation.
    pub fn parse(wire: &str) -> Result<Self, BoardError> {
        let Value::Object(mut root) =
            js_json::parse(wire, 64).map_err(|_| BoardError::unavailable())?
        else {
            return Err(BoardError::unavailable());
        };
        let rev = revision(root.get("rev")).ok_or_else(BoardError::unavailable)?;
        let Some(Value::Array(cards)) = root.remove_named("issues") else {
            return Err(BoardError::unavailable());
        };
        let milestones = match root.remove_named("milestones") {
            Some(Value::Array(milestones)) => milestones,
            None => Vec::new(),
            _ => return Err(BoardError::unavailable()),
        };
        Self::from_cards(rev, cards, &milestones)
    }

    pub(crate) fn from_cards(
        rev: u64,
        cards: Vec<Value>,
        milestones: &[Value],
    ) -> Result<Self, BoardError> {
        if cards.len() > MAX_ISSUES {
            return Err(BoardError::unavailable());
        }
        let mut ids = HashMap::with_capacity(cards.len());
        for (index, card) in cards.iter().enumerate() {
            let id = card_id(card).ok_or_else(BoardError::unavailable)?;
            ids.entry(id.to_vec()).or_insert(index);
        }
        let milestones = milestones
            .iter()
            .map(|item| {
                card_id(item)
                    .map(<[u16]>::to_vec)
                    .ok_or_else(BoardError::unavailable)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            rev,
            cards,
            ids,
            milestones,
            assignments: OnceLock::new(),
        })
    }

    pub fn issue(&self, id: &str) -> Option<String> {
        self.card(id).map(stringify)
    }

    pub(crate) fn into_cards(self) -> Vec<Value> {
        self.cards
    }

    pub fn exact(&self, id: &str) -> Result<String, BoardError> {
        if !valid_id(id) {
            return Err(BoardError::new(
                400,
                "id: An id is 1-64 letters, digits or _ . : -",
            ));
        }
        let item = self
            .card(id)
            .ok_or_else(|| BoardError::new(404, format!("No issue {id}")))?;
        let mut response = format!(r#"{{"rev":{},"item":"#, self.rev);
        js_json::stringify(item, &mut response);
        response.push('}');
        Ok(response)
    }

    pub fn owner_ids(&self, roster: &str) -> Result<String, BoardError> {
        let roster = Roster::parse(roster).ok_or_else(BoardError::unavailable)?;
        let owners = roster
            .display(&self.cards)
            .ok_or_else(BoardError::unavailable)?;
        Ok(stringify(&Value::Object(owners)))
    }

    /// The authenticated transport supplies the exact employee ID for a member session.
    pub fn list(
        &self,
        wire: &str,
        roster: &str,
        member: Option<&[u16]>,
    ) -> Result<String, BoardError> {
        let query = Query::parse(wire)?;
        let mut wanted = HashSet::new();
        if query.mine {
            let member = member
                .filter(|id| !id.is_empty())
                .ok_or_else(|| BoardError::new(400, "mine needs an employee agent session"))?;
            wanted.insert(member.to_vec());
        }
        let roster = Roster::parse(roster).ok_or_else(BoardError::unavailable)?;
        for owner in query.owners {
            wanted.insert(roster.exact_filter(owner, &self.cards)?);
        }
        let owners = roster
            .display(&self.cards)
            .ok_or_else(BoardError::unavailable)?;
        let mut result = format!(r#"{{"rev":{},"issues":["#, self.rev);
        let mut first = true;
        for item in &self.cards {
            let card = as_object(item).ok_or_else(BoardError::unavailable)?;
            if !matches(card, &owners, &wanted, &query.statuses, &query.tags) {
                continue;
            }
            if !std::mem::replace(&mut first, false) {
                result.push(',');
            }
            append_card(&mut result, item, card, &query.fields);
        }
        result.push_str("]}");
        Ok(result)
    }

    fn card(&self, id: &str) -> Option<&Value> {
        let id: Units = id.encode_utf16().collect();
        self.ids.get(&id).map(|&index| &self.cards[index])
    }
}

fn matches(
    card: &Object,
    owners: &Object,
    wanted: &HashSet<Units>,
    statuses: &[Units],
    tags: &[Units],
) -> bool {
    let owner = text(card.get("id"))
        .and_then(|id| text(owners.get_units(id)))
        .or_else(|| raw_owner(card));
    (wanted.is_empty() || wanted.contains(owner.unwrap_or_default()))
        && (statuses.is_empty()
            || text(card.get("status")).is_some_and(|status| contains(statuses, status)))
        && (tags.is_empty() || matching_tags(card, tags))
}

fn matching_tags(card: &Object, tags: &[Units]) -> bool {
    matches!(card.get("tags"), Some(Value::Array(values)) if values.iter().filter_map(|value| text(Some(value))).any(|value| contains(tags, value)))
}

fn contains(values: &[Units], item: &[u16]) -> bool {
    values.iter().any(|value| value == item)
}

fn append_card(output: &mut String, item: &Value, card: &Object, fields: &[Units]) {
    if fields.is_empty() {
        js_json::stringify(item, output);
        return;
    }
    let mut projected = Object::default();
    for field in fields {
        if let Some(value) = card.get_units(field) {
            projected.insert(field.clone(), value.clone());
        }
    }
    js_json::stringify(&Value::Object(projected), output);
}

fn card_id(card: &Value) -> Option<&[u16]> {
    text(as_object(card)?.get("id"))
}

fn revision(value: Option<&Value>) -> Option<u64> {
    let Some(Value::Number(value)) = value else {
        return None;
    };
    ((0.0..=9_007_199_254_740_991.0).contains(value) && value.fract() == 0.0)
        .then_some(*value as u64)
}

pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
}

fn stringify(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}

fn as_object(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(value) => Some(value),
        _ => None,
    }
}

fn text(value: Option<&Value>) -> Option<&[u16]> {
    match value {
        Some(Value::String(value)) => Some(value),
        _ => None,
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(value)) => Some(*value),
        _ => None,
    }
}
pub const ISSUE_TITLE_MAX: usize = 300;

/// Length in the same UTF-16 units used by the saved Board schema.
pub fn title_length(title: &str) -> usize {
    let title: Vec<u16> = title.encode_utf16().collect();
    reverie_core::chat_message::trim(&title).len()
}
