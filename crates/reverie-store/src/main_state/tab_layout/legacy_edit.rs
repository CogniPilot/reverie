//! Prepare one legacy order edit from the layouts observed under the owner queues.
use super::{
    LayoutResult, array, object, parse_layout,
    publication::{layout_sessions, visible_sessions},
    rank_sessions, stage_layout_version,
    state::wire,
    text, version,
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::session_order::{self, Id};
use std::collections::HashSet;

struct Edit<'a> {
    owners: &'a [Value],
    requested: Vec<Id>,
    preferred: Option<Vec<Id>>,
    updated_at: &'a [u16],
}

impl<'a> Edit<'a> {
    fn read(request: &'a Object) -> LayoutResult<Self> {
        let owners = array(request, "owners", "prepared owner layouts")?;
        let requested = session_order::normalize(ids(array(request, "order", "session order")?)?);
        let preferred = preferred(request, &requested)?;
        if preferred.is_none() && owners.len() != 1 {
            return Err("a scoped order edit needs one prepared owner layout".into());
        }
        Ok(Self {
            owners,
            requested,
            preferred,
            updated_at: text(request, "updatedAt", "layout.updatedAt")?,
        })
    }

    fn prepare(self) -> LayoutResult<String> {
        let mut updates = Object::default();
        let mut publications = Vec::new();
        let mut owners = HashSet::new();
        let mut current_order = None;
        for snapshot in self.owners {
            let owner = PreparedOwner::read(snapshot)?;
            if !owners.insert(owner.owner) {
                return Err("an owner layout was prepared more than once".into());
            }
            let requested = self.preferred.as_ref().unwrap_or(&self.requested);
            let (next, changed) = owner.rank(requested.clone(), self.updated_at)?;
            if changed {
                updates.insert(owner.owner.to_vec(), next.clone());
            }
            if self.preferred.is_none() {
                current_order = Some(owner.scoped_order(&next)?);
            }
            publications.push(owner.publication(next));
        }
        let mut result = Object::default();
        result.set("layouts", Value::Object(updates));
        result.set("owners", Value::Array(publications));
        if let Some(preferred) = self.preferred {
            result.set("preferred", wire_order(preferred));
        }
        if let Some(order) = current_order {
            result.set("order", wire_order(order));
        }
        Ok(wire(&Value::Object(result)))
    }
}

struct PreparedOwner<'a> {
    owner: &'a [u16],
    previous: Option<&'a Value>,
    authoritative: &'a Value,
    metadata: &'a Value,
}

impl<'a> PreparedOwner<'a> {
    fn read(snapshot: &'a Value) -> LayoutResult<Self> {
        let snapshot = object(snapshot, "prepared owner layout")?;
        let Some(Value::String(owner)) = snapshot.get("owner") else {
            return Err("layout owner must be a string".into());
        };
        Ok(Self {
            owner,
            previous: snapshot
                .get("current")
                .filter(|value| **value != Value::Null),
            authoritative: snapshot
                .get("authoritative")
                .ok_or("missing authoritative layout")?,
            metadata: snapshot.get("metadata").ok_or("missing layout metadata")?,
        })
    }

    fn rank(&self, requested: Vec<Id>, updated_at: &[u16]) -> LayoutResult<(Value, bool)> {
        let authoritative = wire(self.authoritative);
        let ranked = rank_sessions(&authoritative, &wire(self.metadata), requested, true)?;
        let previous = self.previous.map(wire);
        let changed =
            previous.as_deref() != Some(authoritative.as_str()) || ranked != authoritative;
        if !changed {
            return Ok((self.authoritative.clone(), false));
        }
        let base = self
            .previous
            .map(|value| version(object(value, "saved layout")?))
            .transpose()?;
        let next = stage_layout_version(base.map(|base| base as f64), &ranked, updated_at)?;
        Ok((
            js_json::parse(&next, 128).map_err(|_| "invalid prepared layout")?,
            true,
        ))
    }

    fn scoped_order(&self, next: &Value) -> LayoutResult<Vec<Id>> {
        let Value::Array(metadata) = self.metadata else {
            return Err("invalid layout metadata".into());
        };
        let visible = visible_sessions(metadata)?
            .into_iter()
            .collect::<HashSet<_>>();
        Ok(layout_sessions(&parse_layout(next, false)?)
            .into_iter()
            .filter(|id| visible.contains(id))
            .collect())
    }

    fn publication(self, next: Value) -> Value {
        let mut publication = Object::default();
        publication.set("owner", Value::String(self.owner.to_vec()));
        publication.set("previous", self.previous.cloned().unwrap_or(Value::Null));
        publication.set("next", next);
        publication.set("metadata", self.metadata.clone());
        Value::Object(publication)
    }
}

fn ids(rows: &[Value]) -> LayoutResult<Vec<Id>> {
    rows.iter()
        .map(|id| match id {
            Value::String(id) => Ok(id.clone()),
            _ => Err("session order identifiers must be strings".into()),
        })
        .collect()
}

fn preferred(request: &Object, requested: &[Id]) -> LayoutResult<Option<Vec<Id>>> {
    let Some(known) = request.get("knownSessions") else {
        return Ok(None);
    };
    let Value::Array(known) = known else {
        return Err("known sessions must be an array".into());
    };
    let known = ids(known)?.into_iter().collect::<HashSet<_>>();
    Ok(Some(
        requested
            .iter()
            .filter(|id| known.contains(*id))
            .cloned()
            .collect(),
    ))
}

fn wire_order(order: Vec<Id>) -> Value {
    Value::Array(order.into_iter().map(Value::String).collect())
}

/// Version all affected owner layouts without publishing any partial edit. The
/// store's existing commit checks that the prepared records still match.
pub fn prepare_legacy_order(request: &str) -> LayoutResult<String> {
    let value = js_json::parse(request, 128).map_err(|_| "invalid legacy session order edit")?;
    Edit::read(object(&value, "legacy session order edit")?)?.prepare()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::main_state::tab_layout::state::Layouts;

    const CURRENT: &str = r#"{"version":3,"groups":[],"ungrouped":[{"kind":"session","id":"a"},{"kind":"session","id":"b"}],"updatedAt":"before"}"#;
    const METADATA: &str = r#"[
        {"kind":"session","id":"a","ownerValid":true,"visible":true,"order":0},
        {"kind":"session","id":"b","ownerValid":true,"visible":true,"order":1},
        {"kind":"session","id":"foreign","ownerValid":false,"visible":true,"order":2}
    ]"#;

    #[test]
    fn scoped_edit_keeps_foreign_ids_out_of_the_public_reply_and_commits_once() {
        let request = format!(
            r#"{{"order":["foreign","b","a"],"updatedAt":"now",
                "owners":[{{"owner":"alice","current":{CURRENT},"authoritative":{CURRENT},"metadata":{METADATA}}}]}}"#
        );
        let prepared = prepare_legacy_order(&request).unwrap();
        let result = js_json::parse(&prepared, 128).unwrap();
        let planned = object(&result, "planned").unwrap();
        assert!(planned.get("preferred").is_none());
        assert_eq!(wire(planned.get("order").unwrap()), r#"["b","a"]"#);
        let snapshot = format!(r#"{{"alice":{CURRENT}}}"#);
        let mut layouts = Layouts::read(Some(r#"["a","foreign","b"]"#), Some(&snapshot)).unwrap();
        let changes = wire(planned.get("layouts").unwrap());
        layouts.commit(&changes, &prepared).unwrap();
        assert_eq!(layouts.order().as_deref(), Some(r#"["b","foreign","a"]"#));
        assert!(layouts.commit(&changes, &prepared).is_err());
    }
}
