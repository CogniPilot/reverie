//! Derive the owner layout and its facts from one saved/live Office snapshot.
use super::{
    Kind, Layout, LayoutResult, MAX_REFS, Placement, RefKey, TabRef, object, parse_layout,
    reconcile::{read_fact_rows, reconcile_layout},
    state::wire,
};
use reverie_contracts::js_json::{self, Object, Value};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

struct Observation<'a> {
    id: &'a [u16],
    owned: bool,
    parent: Option<&'a [u16]>,
    created_at: Option<&'a Value>,
}

fn record<'a>(input: &'a Value, owner: &[u16]) -> LayoutResult<Observation<'a>> {
    let row = object(input, "tab record")?;
    let owned = match row.get("owner") {
        Some(Value::String(name)) => name == owner,
        None | Some(Value::Null) => owner.iter().copied().eq("@single".encode_utf16()),
        _ => false,
    };
    Ok(Observation {
        id: super::text(row, "id", "tab record id")?,
        owned,
        parent: units(row.get("parentSessionId")),
        created_at: row.get("createdAt"),
    })
}

fn units(value: Option<&Value>) -> Option<&[u16]> {
    match value {
        Some(Value::String(units)) => Some(units),
        _ => None,
    }
}

struct Records<'a> {
    sessions: Vec<Observation<'a>>,
    webviews: Vec<Observation<'a>>,
    owned_live_ids: HashSet<&'a [u16]>,
}

impl<'a> Records<'a> {
    fn from_snapshot(input: &'a Object, owner: &[u16]) -> LayoutResult<Self> {
        let persisted = super::array(input, "persistedSessions", "persisted sessions")?;
        let live = super::array(input, "liveSessions", "live sessions")?;
        let mut records = Self {
            sessions: Vec::new(),
            webviews: Vec::new(),
            owned_live_ids: HashSet::new(),
        };
        let mut positions = HashMap::new();
        let observations = persisted
            .iter()
            .map(|row| (row, false))
            .chain(live.iter().map(|row| (row, true)));
        for (row, is_live) in observations {
            let observation = record(row, owner)?;
            if is_live && observation.owned {
                records.owned_live_ids.insert(observation.id);
            }
            if let Some(&index) = positions.get(observation.id) {
                // A live row replaces the saved row, including omitted owner
                // and parent fields, without changing its place in the snapshot.
                records.sessions[index] = observation;
            } else {
                positions.insert(observation.id, records.sessions.len());
                records.sessions.push(observation);
            }
        }
        records.webviews = super::array(input, "webviews", "saved webviews")?
            .iter()
            .map(|row| record(row, owner))
            .collect::<LayoutResult<_>>()?;
        Ok(records)
    }

    fn ordered_sessions(&self) -> Vec<&Observation<'_>> {
        let mut owned = self
            .sessions
            .iter()
            .filter(|row| row.owned)
            .collect::<Vec<_>>();
        owned.sort_by(|a, b| {
            let a_time = timestamp(a.created_at);
            let b_time = timestamp(b.created_at);
            a_time
                .partial_cmp(&b_time)
                .unwrap_or(Ordering::Equal)
                .then(a.id.cmp(b.id))
        });
        owned
    }

    fn metadata(&self, ordered: &[&Observation<'_>]) -> Vec<Value> {
        let ranks = ordered
            .iter()
            .enumerate()
            .map(|(i, row)| (row.id, i))
            .collect::<HashMap<_, _>>();
        let sessions = self.sessions.iter().map(|row| {
            let order = ranks.get(row.id).map_or_else(
                || row.created_at.cloned().unwrap_or(Value::Null),
                |&rank| Value::Number(index_number(rank)),
            );
            metadata_row(Kind::Session, row, order)
        });
        let views = self.webviews.iter().enumerate().map(|(index, row)| {
            metadata_row(
                Kind::Webview,
                row,
                Value::Number(index_number(ordered.len() + index)),
            )
        });
        sessions.chain(views).collect()
    }
}

fn timestamp(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(time)) => *time,
        _ => 0.0,
    }
}

fn index_number(index: usize) -> f64 {
    // Observation counts are bounded by the size of the in-memory JSON.
    index as f64
}

fn metadata_row(kind: Kind, observation: &Observation<'_>, order: Value) -> Value {
    let mut row = Object::default();
    row.set("kind", Value::String(kind.name().encode_utf16().collect()));
    row.set("id", Value::String(observation.id.to_vec()));
    row.set("ownerValid", Value::Bool(observation.owned));
    row.set("visible", Value::Bool(true));
    row.set("order", order);
    if kind == Kind::Session
        && let Some(parent) = observation.parent
    {
        row.set("parentSessionId", Value::String(parent.to_vec()));
    }
    Value::Object(row)
}

fn initial_layout(
    input: &Object,
    records: &Records<'_>,
    ordered: &[&Observation<'_>],
) -> LayoutResult<Layout> {
    let mut unplaced = ordered
        .iter()
        .map(|&row| (row.id, row))
        .collect::<HashMap<_, _>>();
    let mut refs = Vec::new();
    if let Some(Value::Array(order)) = input.get("sessionOrder") {
        for id in order.iter().filter_map(|value| units(Some(value))) {
            if let Some(row) = unplaced.remove(id) {
                refs.push(session_ref(row, &records.owned_live_ids));
            }
        }
    }
    refs.extend(
        ordered
            .iter()
            .filter(|row| unplaced.contains_key(row.id))
            .map(|row| session_ref(row, &records.owned_live_ids)),
    );
    refs.extend(
        records
            .webviews
            .iter()
            .filter(|row| row.owned)
            .map(|row| TabRef {
                key: RefKey {
                    kind: Kind::Webview,
                    id: row.id.to_vec(),
                },
                placement: Placement::Inherited,
                focus: false,
            }),
    );
    let updated_at = super::text(input, "updatedAt", "layout.updatedAt")?;
    if refs.len() > MAX_REFS as usize {
        return Err(format!("layout cannot contain more than {MAX_REFS} refs"));
    }
    Ok(Layout {
        version: 0,
        groups: Vec::new(),
        ungrouped: refs,
        updated_at: updated_at.to_vec(),
    })
}

fn session_ref(row: &Observation<'_>, live_ids: &HashSet<&[u16]>) -> TabRef {
    // Legacy order already placed children of live parents by hand.
    let placement = if row.parent.is_some_and(|id| live_ids.contains(id)) {
        Placement::Manual
    } else {
        Placement::Inherited
    };
    TabRef {
        key: RefKey {
            kind: Kind::Session,
            id: row.id.to_vec(),
        },
        placement,
        focus: false,
    }
}

fn remove_webview_refs(container: &mut Object, field: &str, id: &[u16]) {
    if let Some(Value::Array(refs)) = container.get_mut(field) {
        refs.retain(|tab| {
            !matches!(tab, Value::Object(tab)
                if units(tab.get("kind")).is_some_and(|kind| kind.iter().copied().eq("webview".encode_utf16()))
                    && units(tab.get("id")) == Some(id))
        });
    }
}

fn layout_after_webview_deletion(layout: &Value, id: &[u16]) -> LayoutResult<Layout> {
    let mut layout = object(layout, "layout")?.clone();
    remove_webview_refs(&mut layout, "ungrouped", id);
    if let Some(Value::Array(groups)) = layout.get_mut("groups") {
        for group in groups {
            if let Value::Object(group) = group {
                remove_webview_refs(group, "refs", id);
            }
        }
    }
    parse_layout(&Value::Object(layout), true)
}

/// Reconcile an already saved layout or import the owner's legacy flat order.
/// Return its exact owner facts for subsequent editing and publication.
pub fn prepare_owner_layout(snapshot: &str) -> LayoutResult<String> {
    let snapshot = js_json::parse(snapshot, 128).map_err(|_| "invalid tab layout snapshot")?;
    let input = object(&snapshot, "tab layout snapshot")?;
    let owner = units(input.get("owner")).ok_or("layout owner must be a string")?;
    let records = Records::from_snapshot(input, owner)?;
    let ordered = records.ordered_sessions();
    let metadata = records.metadata(&ordered);
    let current = input.get("current").filter(|value| js_json::truthy(value));
    let mut layout = match (current, units(input.get("deletedWebviewId"))) {
        (Some(layout), Some(id)) => layout_after_webview_deletion(layout, id)?,
        (Some(layout), None) => parse_layout(layout, true)?,
        (None, _) => initial_layout(input, &records, &ordered)?,
    };
    reconcile_layout(&mut layout, &read_fact_rows(&metadata)?)?;
    let mut result = Object::default();
    result.set("layout", layout.wire());
    result.set("metadata", Value::Array(metadata));
    result.set("created", Value::Bool(current.is_none()));
    Ok(wire(&Value::Object(result)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_exact_owner_ids_and_keeps_only_live_lineage_facts() {
        let snapshot = r#"{
            "owner":"constructor",
            "sessionOrder":["stopped","\ud800","stopped","foreign"],
            "persistedSessions":[
                {"id":"stopped","owner":"constructor","createdAt":4,"parentSessionId":"parent"},
                {"id":"\ud800","owner":"constructor","createdAt":1,"parentSessionId":"parent"},
                {"id":"foreign","owner":"constructor","createdAt":2}
            ],
            "liveSessions":[
                {"id":"parent","owner":"constructor","createdAt":0},
                {"id":"\ud800","owner":"constructor","createdAt":3},
                {"id":"foreign","createdAt":2}
            ],
            "webviews":[{"id":"v","owner":"constructor"}],
            "updatedAt":"now"
        }"#;
        let result = js_json::parse(&prepare_owner_layout(snapshot).unwrap(), 128).unwrap();
        let result = object(&result, "result").unwrap();
        assert_eq!(result.get("created"), Some(&Value::Bool(true)));
        assert_eq!(
            wire(result.get("layout").unwrap()),
            r#"{"version":0,"groups":[],"ungrouped":[{"kind":"session","id":"stopped","placement":"manual"},{"kind":"session","id":"\ud800"},{"kind":"session","id":"parent"},{"kind":"webview","id":"v"}],"updatedAt":"now"}"#
        );
        let metadata = super::super::array(result, "metadata", "metadata").unwrap();
        let live = object(&metadata[1], "live").unwrap();
        assert!(live.get("parentSessionId").is_none());
        let foreign = object(&metadata[2], "foreign").unwrap();
        assert_eq!(foreign.get("ownerValid"), Some(&Value::Bool(false)));
    }
}
