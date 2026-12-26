//! Project committed owner layouts to the global compatibility order and its SSE deltas.
use super::super::StaleSessionSweep;
use super::{
    Kind, Layout, LayoutResult, array, object, parse_layout, ref_key, state::wire, version,
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::session_order::{self, Id, Projection};
use std::collections::HashSet;

struct OwnerProjection {
    owner: Id,
    previous: Vec<Id>,
    before_ids: HashSet<Id>,
    excluded: HashSet<Id>,
    current: Projection,
}

pub(super) struct LayoutWrites<'a> {
    pub(super) current: &'a Object,
    pub(super) updates: &'a Object,
    pub(super) stale: Option<&'a StaleSessionSweep>,
}

impl OwnerProjection {
    fn read(value: &Value, writes: Option<&LayoutWrites<'_>>) -> LayoutResult<Self> {
        let row = object(value, "tab layout publication")?;
        let Some(Value::String(owner)) = row.get("owner") else {
            return Err("layout publication owner must be a string".into());
        };
        let visible = visible_sessions(array(row, "metadata", "tab layout metadata")?)?;
        let excluded = order(row.get("excludedSessionIds"))
            .into_iter()
            .collect::<HashSet<_>>();
        let mut before_ids = excluded.clone();
        before_ids.extend(visible.iter().cloned());
        let visible = visible
            .into_iter()
            .filter(|id| !excluded.contains(id))
            .collect::<Vec<_>>();
        let visible_set = visible.iter().map(Vec::as_slice).collect::<HashSet<_>>();
        let previous = previous_sessions(row)?
            .into_iter()
            .filter(|id| visible_set.contains(id.as_slice()) || excluded.contains(id))
            .collect();
        let next = proposed_layout(row, owner, writes)?;
        if writes.is_some_and(|writes| writes.stale.is_some())
            && next.iter().any(|id| excluded.contains(id))
        {
            return Err("The proposed layout retains a stale session being removed".into());
        }
        let order = next
            .into_iter()
            .filter(|id| visible_set.contains(id.as_slice()))
            .collect::<Vec<_>>();
        let owned = session_order::merge(order.clone(), visible);
        Ok(Self {
            owner: owner.clone(),
            previous,
            before_ids,
            excluded,
            current: Projection { owned, order },
        })
    }

    fn changed_order(self, before: &[Id], after: &[Id]) -> Option<(Id, Vec<Id>)> {
        let current_ids = self
            .current
            .owned
            .iter()
            .map(Vec::as_slice)
            .collect::<HashSet<_>>();
        let previous = before.iter().filter(|id| self.before_ids.contains(*id));
        let current = after
            .iter()
            .filter(|id| current_ids.contains(id.as_slice()));
        let moved = !previous.eq(current.clone());
        (moved || self.previous != self.current.order)
            .then(|| (self.owner, current.cloned().collect()))
    }
}

pub(super) fn visible_sessions(rows: &[Value]) -> LayoutResult<Vec<Id>> {
    let mut ids = Vec::new();
    for row in rows {
        let row = object(row, "tab layout fact")?;
        let key = ref_key(row, "metadata")?;
        if key.kind == Kind::Session
            && ["visible", "ownerValid"]
                .into_iter()
                .all(|field| row.get(field).is_some_and(js_json::truthy))
        {
            ids.push(key.id);
        }
    }
    Ok(ids)
}

fn previous_sessions(row: &Object) -> LayoutResult<Vec<Id>> {
    match row.get("previous") {
        None | Some(Value::Null) => Ok(Vec::new()),
        // A repair can replace a legacy record containing duplicate refs.
        Some(value) => Ok(session_order::normalize(layout_sessions(&parse_layout(
            value, true,
        )?))),
    }
}

fn proposed_layout(
    row: &Object,
    owner: &[u16],
    writes: Option<&LayoutWrites<'_>>,
) -> LayoutResult<Vec<Id>> {
    let next = parse_layout(row.get("next").ok_or("missing next tab layout")?, false)?;
    let order = layout_sessions(&next);
    if let Some(writes) = writes
        && let Some(update) = writes.updates.get_units(owner)
    {
        let saved = writes
            .current
            .get_units(owner)
            .filter(|value| **value != Value::Null);
        verify_layout_write(row, saved, next, update)?;
    }
    Ok(order)
}

fn verify_layout_write(
    row: &Object,
    saved: Option<&Value>,
    next: Layout,
    update: &Value,
) -> LayoutResult<()> {
    let previous = row.get("previous").filter(|value| **value != Value::Null);
    if saved.map(wire) != previous.map(wire) {
        return Err("The owner tab layout changed before publication".into());
    }
    let valid_version = match saved {
        Some(saved) => {
            next.version.checked_sub(1) == Some(version(object(saved, "current tab layout")?)?)
        }
        None => next.version <= 1,
    };
    if !valid_version {
        return Err("The owner tab layout version must advance by one".into());
    }
    if next.wire() != *update {
        return Err("The saved tab layout must match its order publication".into());
    }
    Ok(())
}

pub(super) fn layout_sessions(layout: &Layout) -> Vec<Id> {
    layout
        .containers()
        .flatten()
        .filter(|tab| tab.key.kind == Kind::Session)
        .map(|tab| tab.key.id.clone())
        .collect()
}

fn order(value: Option<&Value>) -> Vec<Id> {
    match value {
        Some(Value::Array(ids)) => session_order::normalize(ids.iter().filter_map(|id| match id {
            Value::String(units) => Some(units.clone()),
            _ => None,
        })),
        _ => Vec::new(),
    }
}

fn wire_order(ids: Vec<Id>) -> Value {
    Value::Array(ids.into_iter().map(Value::String).collect())
}

pub(super) fn project_order(
    current: Option<&Value>,
    publication: &str,
    writes: Option<LayoutWrites<'_>>,
) -> LayoutResult<Object> {
    let value = js_json::parse(publication, 128).map_err(|_| "invalid tab layout publication")?;
    let payload = object(&value, "tab layout publication")?;
    let owners = array(payload, "owners", "layout publication owners")?
        .iter()
        .map(|value| OwnerProjection::read(value, writes.as_ref()))
        .collect::<LayoutResult<Vec<_>>>()?;
    if let Some(writes) = writes {
        if let Some(sweep) = writes.stale {
            verify_stale_exclusions(&owners, sweep)?;
        }
        let owners = owners
            .iter()
            .map(|owner| &owner.owner)
            .collect::<HashSet<_>>();
        if writes
            .updates
            .entries()
            .iter()
            .any(|(owner, _)| !owners.contains(owner))
        {
            return Err("Every saved tab layout needs an order publication".into());
        }
    }
    let preferred = payload.get("preferred").map(|value| order(Some(value)));
    let before = order(current);
    let removed = owners
        .iter()
        .flat_map(|owner| &owner.excluded)
        .collect::<HashSet<_>>();
    let retained = before
        .iter()
        .filter(|id| !removed.contains(id))
        .cloned()
        .collect();
    let projected = owners.iter().map(|owner| Projection {
        owned: owner.current.owned.clone(),
        order: owner.current.order.clone(),
    });
    let after = session_order::recompose(retained, projected, preferred);
    let mut changes = Object::default();
    for (owner, order) in owners
        .into_iter()
        .filter_map(|owner| owner.changed_order(&before, &after))
    {
        changes.insert(owner, wire_order(order));
    }
    let mut result = Object::default();
    result.set("globalChanged", Value::Bool(before != after));
    result.set("sessionOrder", wire_order(after));
    result.set("changedOwnerOrders", Value::Object(changes));
    Ok(result)
}

fn verify_stale_exclusions(
    owners: &[OwnerProjection],
    sweep: &StaleSessionSweep,
) -> LayoutResult<()> {
    let expected: HashSet<_> = sweep
        .summaries()
        .map(|row| (&row.layout_owner, &row.id))
        .collect();
    let actual: HashSet<_> = owners
        .iter()
        .flat_map(|owner| owner.excluded.iter().map(|id| (&owner.owner, id)))
        .collect();
    let distinct_owners: HashSet<_> = owners.iter().map(|owner| &owner.owner).collect();
    if expected != actual
        || distinct_owners.len() != owners.len()
        || owners.iter().any(|owner| owner.excluded.is_empty())
    {
        return Err("Stale session cleanup does not match the tab layout publication".into());
    }
    Ok(())
}

/// Inspect a proposed publication without altering the layout store.
pub fn preview_order(current: &str, publication: &str) -> LayoutResult<String> {
    let current = js_json::parse(current, 128).map_err(|_| "invalid global session order")?;
    Ok(wire(&Value::Object(project_order(
        Some(&current),
        publication,
        None,
    )?)))
}
