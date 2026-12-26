//! Merge the Office's authorized live, stored, audit, transcript and tmux views.
mod prompts;
mod search;

use prompts::Prompts;
use reverie_contracts::js_json::{self, Object, Value};
pub use search::filter_and_paginate;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
};

const STORED_FIELDS: &[&str] = &[
    "name",
    "mode",
    "status",
    "workingDir",
    "createdAt",
    "lastActivityAt",
    "pinned",
    "pinnedAt",
];
const LIVE_FIELDS: &[&str] = &["isWorking", "claudeSessionId"];
const HISTORY_FIELDS: &[&str] = &[
    "workingDir",
    "sizeBytes",
    "firstPrompt",
    "lastPrompt",
    "projectKey",
    "gitBranch",
    "worktreeName",
    "worktreeRepo",
    "mode",
    "resumeId",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    History,
    Lifecycle,
    Stored,
    Live,
    Mux,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::History => "history",
            Self::Lifecycle => "lifecycle",
            Self::Stored => "persisted",
            Self::Live => "live",
            Self::Mux => "mux",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Stored | Self::Live => "id",
            _ => "sessionId",
        }
    }

    fn uses_alias(self) -> bool {
        matches!(self, Self::History | Self::Lifecycle)
    }
}

#[derive(Default)]
struct Row {
    fields: Object,
    sources: Vec<Source>,
}

impl Row {
    fn copy(&mut self, from: &Object, keys: &[&str]) {
        for &key in keys {
            if let Some(value) = from.get(key) {
                self.fields.set(key, value.clone());
            }
        }
    }

    fn first(&mut self, key: &str, value: Option<&Value>) {
        if self.fields.get(key).is_none()
            && let Some(value) = value
        {
            self.fields.set(key, value.clone());
        }
    }

    fn apply(&mut self, source: Source, from: &Object) {
        if !self.sources.contains(&source) {
            self.sources.push(source);
        }
        match source {
            Source::History => {
                self.copy(from, HISTORY_FIELDS);
                self.first(
                    "lastActivityAt",
                    number(from, "lastModifiedAt").map(Value::Number).as_ref(),
                );
            }
            Source::Lifecycle => {
                self.first("name", from.get("name"));
                self.first("mode", from.get("mode"));
                self.first(
                    "lastActivityAt",
                    number(from, "ts").map(Value::Number).as_ref(),
                );
            }
            Source::Stored => self.copy(from, STORED_FIELDS),
            Source::Live => {
                self.copy(from, STORED_FIELDS);
                self.copy(from, LIVE_FIELDS);
            }
            Source::Mux => {
                self.copy(from, &["mode", "remote"]);
                if present(from, "stats") {
                    self.copy(from, &["stats"]);
                }
            }
        }
    }

    fn finish(mut self, id: &[u16], pending: bool, prompts: &Prompts<'_>) -> Option<Object> {
        if pending {
            self.fields.set("claudeSessionIdPending", Value::Bool(true));
            for field in ["claudeSessionId", "firstPrompt", "lastPrompt"] {
                self.fields.remove_named(field);
            }
        } else {
            prompts.fill(&mut self.fields, self.sources.contains(&Source::History));
        }
        let real = self
            .sources
            .iter()
            .any(|source| matches!(source, Source::History | Source::Live | Source::Stored));
        if !real && !present(&self.fields, "firstPrompt") {
            return None;
        }
        self.fields.set("sessionId", Value::String(id.to_vec()));
        self.fields.set(
            "sources",
            Value::Array(
                self.sources
                    .iter()
                    .map(|source| Value::String(source.name().encode_utf16().collect()))
                    .collect(),
            ),
        );
        Some(self.fields)
    }
}

#[derive(Default)]
struct ConversationOwners<'a> {
    pending: HashMap<&'a [u16], bool>,
    aliases: HashMap<&'a [u16], &'a [u16]>,
}

impl<'a> ConversationOwners<'a> {
    fn from_sources(sources: &'a Object) -> Self {
        let handles = || rows(sources, "persisted").chain(rows(sources, "live"));
        let pending = handles()
            .filter_map(|row| Some((text(row, "id")?, present(row, "claudeSessionIdPending"))))
            .collect::<HashMap<_, _>>();
        let aliases = handles()
            .filter_map(|row| {
                let id = text(row, "id")?;
                let alias = text(row, "claudeSessionId")?;
                (id != alias && pending.get(id) != Some(&true)).then_some((alias, id))
            })
            .collect();
        Self { pending, aliases }
    }

    fn owner(&self, source: Source, id: &'a [u16]) -> &'a [u16] {
        if source.uses_alias() {
            self.aliases.get(id).copied().unwrap_or(id)
        } else {
            id
        }
    }
}

/// Project the session manager rows from already-authorized inputs.
pub fn merge(sources: &Object) -> Vec<Value> {
    let conversations = ConversationOwners::from_sources(sources);
    let mut merged = BTreeMap::<&[u16], Row>::new();
    for source in [
        Source::History,
        Source::Lifecycle,
        Source::Stored,
        Source::Live,
        Source::Mux,
    ] {
        for input in rows(sources, source.name()) {
            if let Some(id) = text(input, source.id()) {
                merged
                    .entry(conversations.owner(source, id))
                    .or_default()
                    .apply(source, input);
            }
        }
    }
    let prompts = Prompts::from_history(rows(sources, "history"));
    let mut items = merged
        .into_iter()
        .filter_map(|(id, row)| {
            row.finish(id, conversations.pending.get(id) == Some(&true), &prompts)
        })
        .collect::<Vec<_>>();
    items.sort_by(order);
    items.into_iter().map(Value::Object).collect()
}

fn order(left: &Object, right: &Object) -> Ordering {
    let pinned = |row: &Object| matches!(row.get("pinned"), Some(Value::Bool(true)));
    pinned(right)
        .cmp(&pinned(left))
        .then_with(|| {
            if pinned(left) {
                descending(left, right, "pinnedAt")
            } else {
                Ordering::Equal
            }
        })
        .then_with(|| descending(left, right, "lastActivityAt"))
        .then_with(|| descending(left, right, "createdAt"))
        .then_with(|| text(left, "sessionId").cmp(&text(right, "sessionId")))
}

fn descending(left: &Object, right: &Object, key: &str) -> Ordering {
    number(right, key)
        .partial_cmp(&number(left, key))
        .unwrap_or(Ordering::Equal)
}

fn rows<'a>(sources: &'a Object, key: &str) -> impl Iterator<Item = &'a Object> {
    let values = match sources.get(key) {
        Some(Value::Array(values)) => values.as_slice(),
        _ => &[],
    };
    values.iter().filter_map(object)
}

pub(super) fn object(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(row) => Some(row),
        _ => None,
    }
}

pub(super) fn text<'a>(row: &'a Object, key: &str) -> Option<&'a [u16]> {
    match row.get(key) {
        Some(Value::String(units)) => Some(units),
        _ => None,
    }
}

pub(super) fn number(row: &Object, key: &str) -> Option<f64> {
    match row.get(key) {
        Some(Value::Number(value)) => Some(*value),
        _ => None,
    }
}

fn present(row: &Object, key: &str) -> bool {
    row.get(key).is_some_and(js_json::truthy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_live_conversation_never_inherits_the_saved_prompt() {
        let Value::Object(sources) = js_json::parse(
            r#"{
          "persisted":[{"id":"seat","workingDir":"/case","claudeSessionId":"old"}],
          "live":[{"id":"seat","claudeSessionIdPending":true}],
          "history":[{"sessionId":"old","workingDir":"/case","firstPrompt":"older turn"}]
        }"#,
            8,
        )
        .unwrap() else {
            panic!("expected unified sources");
        };
        let projected = merge(&sources);
        let seat = projected
            .iter()
            .filter_map(object)
            .find(|row| {
                text(row, "sessionId")
                    .is_some_and(|id| id.iter().copied().eq("seat".encode_utf16()))
            })
            .unwrap();
        assert_eq!(seat.get("claudeSessionIdPending"), Some(&Value::Bool(true)));
        assert!(seat.get("claudeSessionId").is_none());
        assert!(seat.get("firstPrompt").is_none());
        assert_eq!(projected.len(), 2);
    }
}
