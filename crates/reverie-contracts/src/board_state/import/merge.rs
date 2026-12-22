use super::{BoardError, Object, Plan, Result, State, Value};
use std::collections::{HashMap, HashSet};

impl Plan {
    pub(super) fn change(&self, state: &mut State) -> Result<()> {
        let target = &mut state.normalized;
        if let Some(schedule) = &self.schedule {
            upsert(rows(target, "issues")?, &schedule.issues, issue)?;
            target.set("marks", Value::Array(schedule.marks.clone()));
        }
        if let Some(content) = &self.content {
            upsert(rows(target, "wins")?, &content.wins, |_, next| next)?;
            upsert(rows(target, "blockers")?, &content.blockers, blocker)?;
            let decisions = rows(target, "decisions")?;
            require_choices(decisions, &content.decisions)?;
            upsert(decisions, &content.decisions, decision)?;
            merge_map(target, "agents", &content.agents)?;
            merge_map(target, "plans", &content.plans)?;
        }
        Ok(())
    }
}

fn require_choices(existing: &[Value], incoming: &[Value]) -> Result<()> {
    let ids = existing
        .iter()
        .filter_map(row)
        .filter_map(id)
        .collect::<HashSet<_>>();
    for decision in incoming.iter().filter_map(row) {
        let id = id(decision).ok_or_else(BoardError::unavailable)?;
        if decision.get("options").is_none() && !ids.contains(id) {
            return Err(BoardError::new(
                400,
                format!(
                    "New imported decision {} needs 2–10 options. Preserve legacy cards in place; add choices with decision update.",
                    String::from_utf16_lossy(id)
                ),
            ));
        }
    }
    Ok(())
}

fn rows<'a>(state: &'a mut Object, key: &str) -> Result<&'a mut Vec<Value>> {
    match state.get_mut(key) {
        Some(Value::Array(rows)) => Ok(rows),
        _ => Err(BoardError::unavailable()),
    }
}

fn upsert(
    existing: &mut Vec<Value>,
    incoming: &[Value],
    keep: impl Fn(&Object, Object) -> Object,
) -> Result<()> {
    let mut indices = existing
        .iter()
        .enumerate()
        .filter_map(|(index, value)| Some((id(row(value)?)?.to_vec(), index)))
        .collect::<HashMap<_, _>>();
    for item in incoming {
        let next = row(item).ok_or_else(BoardError::unavailable)?;
        let id = id(next).ok_or_else(BoardError::unavailable)?;
        if let Some(&index) = indices.get(id) {
            let old = row(&existing[index]).ok_or_else(BoardError::unavailable)?;
            existing[index] = Value::Object(keep(old, next.clone()));
        } else {
            indices.insert(id.to_vec(), existing.len());
            existing.push(item.clone());
        }
    }
    Ok(())
}

fn issue(old: &Object, mut next: Object) -> Object {
    retain(old, &mut next, "createdAt");
    if next.get("doneAt").is_some() {
        retain(old, &mut next, "doneAt");
    }
    next
}

fn blocker(old: &Object, mut next: Object) -> Object {
    retain(old, &mut next, "clearedAt");
    retain(old, &mut next, "clearedBy");
    next
}

fn decision(old: &Object, mut next: Object) -> Object {
    if old.get("chosen").is_some() {
        next.remove_named("options");
    }
    next.remove_named("at");
    let mut merged = old.clone();
    for (key, value) in next.into_entries() {
        merged.insert(key, value);
    }
    merged
}

fn retain(old: &Object, next: &mut Object, key: &str) {
    if let Some(value) = old.get(key) {
        next.set(key, value.clone());
    }
}

fn merge_map(state: &mut Object, key: &str, incoming: &Object) -> Result<()> {
    let Some(Value::Object(current)) = state.get_mut(key) else {
        return Err(BoardError::unavailable());
    };
    for (id, entry) in incoming.entries() {
        current.insert(id.clone(), entry.clone());
    }
    Ok(())
}

fn row(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(row) => Some(row),
        _ => None,
    }
}

fn id(row: &Object) -> Option<&[u16]> {
    match row.get("id") {
        Some(Value::String(id)) => Some(id),
        _ => None,
    }
}
