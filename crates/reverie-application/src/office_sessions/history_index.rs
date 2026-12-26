//! Bounded past-session search snapshot and its single-flight rebuild admission.
use super::unified::{number, object, text};
use reverie_contracts::js_json::{self, Object, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

const CAPACITY: usize = 400;
const TTL_MS: f64 = 60_000.0;

#[derive(Default)]
pub struct HistoryIndex {
    snapshot: Option<(f64, String)>,
    refresh: Option<Arc<()>>,
}

/// Proof that the caller owns the one pending rebuild of this index.
pub struct HistoryRefresh(Arc<()>);

impl HistoryIndex {
    pub fn replace(&mut self, mut rows: Vec<Value>, now: f64) {
        rows.truncate(CAPACITY);
        let mut snapshot = Object::default();
        snapshot.set("items", Value::Array(rows));
        snapshot.set("updatedAt", Value::Number(now));
        let mut wire = String::new();
        js_json::stringify(&Value::Object(snapshot), &mut wire);
        self.snapshot = Some((now, wire));
    }

    /// Unscoped search input. The search route applies the caller's owner filter.
    pub fn snapshot(&self) -> &str {
        self.snapshot
            .as_ref()
            .map_or(r#"{"items":[],"updatedAt":0}"#, |(_, wire)| wire)
    }

    pub fn is_stale(&self, now: f64, ttl_ms: Option<f64>) -> bool {
        self.snapshot
            .as_ref()
            .is_none_or(|(updated, _)| *updated == 0.0 || now - updated > ttl_ms.unwrap_or(TTL_MS))
    }

    pub fn begin_refresh(&mut self, now: f64) -> Option<HistoryRefresh> {
        if self.refresh.is_some() || !self.is_stale(now, None) {
            return None;
        }
        let claim = Arc::new(());
        self.refresh = Some(Arc::clone(&claim));
        Some(HistoryRefresh(claim))
    }

    pub fn finish_refresh(&mut self, claim: &HistoryRefresh) {
        if self
            .refresh
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &claim.0))
        {
            self.refresh = None;
        }
    }
}

/// Project only the fields used by search, retaining the unscoped row's owner.
pub fn project(rows: &[Value], owners: &[Value], live: &[Value]) -> Vec<Value> {
    let owners: HashMap<_, _> = owners.iter().filter_map(binding).collect();
    let live: HashSet<_> = live.iter().filter_map(units).collect();
    rows.iter()
        .filter_map(object)
        .filter_map(|row| project_row(row, &owners, &live))
        .take(CAPACITY)
        .map(Value::Object)
        .collect()
}

fn binding(value: &Value) -> Option<(&[u16], &[u16])> {
    match value {
        Value::Array(pair) if pair.len() == 2 => Some((units(&pair[0])?, units(&pair[1])?)),
        _ => None,
    }
}

fn units(value: &Value) -> Option<&[u16]> {
    match value {
        Value::String(units) => Some(units),
        _ => None,
    }
}

fn project_row(
    row: &Object,
    owners: &HashMap<&[u16], &[u16]>,
    live: &HashSet<&[u16]>,
) -> Option<Object> {
    let id = text(row, "sessionId")?;
    let name = text(row, "name").unwrap_or_default();
    let directory = text(row, "workingDir").unwrap_or_default();
    if name.is_empty() && directory.is_empty() {
        return None;
    }
    let mut item = Object::default();
    item.set("sessionId", Value::String(id.to_vec()));
    item.set("name", Value::String(name.to_vec()));
    item.set("workingDir", Value::String(directory.to_vec()));
    if let Some(conversation) = text(row, "claudeSessionId") {
        item.set("claudeSessionId", Value::String(conversation.to_vec()));
    }
    let timestamp = number(row, "lastActivityAt")
        .or_else(|| number(row, "createdAt"))
        .unwrap_or_default();
    item.set("timestamp", Value::Number(timestamp));
    if let Some(owner) = owners.get(id) {
        item.set("owner", Value::String(owner.to_vec()));
    }
    item.set("live", Value::Bool(live.contains(id)));
    Some(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_original_claim_can_finish_a_refresh() {
        let mut index = HistoryIndex::default();
        let mut other = HistoryIndex::default();
        let foreign = other.begin_refresh(1.0).unwrap();
        let claim = index.begin_refresh(1.0).unwrap();
        index.finish_refresh(&foreign);
        assert!(index.begin_refresh(1.0).is_none());
        index.finish_refresh(&claim);
        let replacement = index.begin_refresh(1.0).unwrap();
        index.finish_refresh(&claim);
        assert!(index.begin_refresh(1.0).is_none());
        index.finish_refresh(&replacement);
        assert!(index.begin_refresh(1.0).is_some());
    }
}
