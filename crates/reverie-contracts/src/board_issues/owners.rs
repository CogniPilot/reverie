use super::{BoardError, Units, as_object, text};
use crate::js_json::{self, Object, Value};
use reverie_core::chat_message::{lowercase, trim};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Roster {
    ids: HashSet<Units>,
    names: HashMap<Units, Name>,
}

struct Name {
    id: Units,
    same: bool,
    count: usize,
}

impl Roster {
    pub(super) fn parse(wire: &str) -> Option<Self> {
        Self::from_rows(&roster_rows(wire)?)
    }

    pub(super) fn from_rows(rows: &[Value]) -> Option<Self> {
        let mut roster = Self::default();
        for row in rows {
            let row = as_object(row)?;
            let id = text(row.get("id"))?;
            let key = name_key(text(row.get("name"))?);
            roster.ids.insert(id.to_vec());
            roster
                .names
                .entry(key)
                .and_modify(|name| {
                    name.same &= name.id == id;
                    name.count += 1;
                })
                .or_insert_with(|| Name {
                    id: id.to_vec(),
                    same: true,
                    count: 1,
                });
        }
        Some(roster)
    }

    fn resolve_display(&self, reference: &[u16]) -> Option<&[u16]> {
        self.ids.get(reference).map(Vec::as_slice).or_else(|| {
            let name = self.names.get(&name_key(reference))?;
            name.same.then_some(name.id.as_slice())
        })
    }

    pub(super) fn display(&self, cards: &[Value]) -> Option<Object> {
        let mut resolved = Object::default();
        for card in cards {
            let card = as_object(card)?;
            let id = text(card.get("id"))?;
            let reference = text(card.get("owner"))
                .filter(|value| !value.is_empty())
                .or_else(|| text(card.get("ownerLabel")));
            if let Some(owner) = reference
                .filter(|value| !value.is_empty())
                .and_then(|value| self.resolve_display(value))
                .filter(|owner| !owner.is_empty())
            {
                resolved.insert(id.to_vec(), Value::String(owner.to_vec()));
            }
        }
        Some(resolved)
    }

    pub(super) fn exact_filter(
        &self,
        reference: Units,
        cards: &[Value],
    ) -> Result<Units, BoardError> {
        if self.ids.contains(&reference) {
            return Ok(reference);
        }
        if let Some(name) = self.names.get(&name_key(&reference)) {
            if name.count == 1 {
                return Ok(name.id.clone());
            }
            return Err(BoardError::new(
                400,
                format!(
                    "owner: \"{}\" names {} members; use the id",
                    String::from_utf16_lossy(&reference),
                    name.count
                ),
            ));
        }
        if cards
            .iter()
            .filter_map(as_object)
            .any(|card| raw_owner(card) == Some(&reference))
        {
            return Ok(reference);
        }
        Err(BoardError::new(
            400,
            format!(
                "owner: no member is called \"{}\"",
                String::from_utf16_lossy(&reference)
            ),
        ))
    }
}

pub(super) fn roster_rows(wire: &str) -> Option<Vec<Value>> {
    let Value::Array(rows) = js_json::parse(wire, 3).ok()? else {
        return None;
    };
    Some(rows)
}

pub(super) fn raw_owner(card: &Object) -> Option<&[u16]> {
    text(card.get("owner")).or_else(|| text(card.get("ownerLabel")))
}

fn name_key(name: &[u16]) -> Units {
    lowercase(trim(name))
}
