//! Transcript joins for rows whose own prompts are still missing.
use super::{number, present, text};
use reverie_contracts::js_json::{Object, Value};
use std::collections::{HashMap, hash_map::Entry};

#[derive(Default)]
struct PromptIndex<'a> {
    conversation: HashMap<&'a [u16], &'a [u16]>,
    directory: HashMap<&'a [u16], (f64, &'a [u16])>,
}

impl<'a> PromptIndex<'a> {
    fn observe(&mut self, row: &'a Object, field: &str) {
        let Some(prompt) = text(row, field).filter(|value| !value.is_empty()) else {
            return;
        };
        if let Some(session) = text(row, "sessionId") {
            self.conversation.insert(session, prompt);
        }
        if let Some(directory) = text(row, "workingDir").filter(|value| !value.is_empty()) {
            let at = number(row, "lastModifiedAt").unwrap_or(f64::NEG_INFINITY);
            match self.directory.entry(directory) {
                Entry::Vacant(entry) => {
                    entry.insert((at, prompt));
                }
                Entry::Occupied(mut entry) if at > entry.get().0 => {
                    entry.insert((at, prompt));
                }
                Entry::Occupied(_) => {}
            }
        }
    }

    fn fill(&self, row: &mut Object, field: &str, has_history: bool) {
        if present(row, field) {
            return;
        }
        let prompt = text(row, "claudeSessionId")
            .filter(|id| !id.is_empty())
            .and_then(|id| self.conversation.get(id).copied())
            .or_else(|| {
                // A scanned transcript with no prompt must never borrow another
                // conversation's prompt just because it used the same directory.
                if has_history {
                    return None;
                }
                let directory = text(row, "workingDir")?;
                self.directory.get(directory).map(|&(_, value)| value)
            });
        if let Some(prompt) = prompt {
            row.set(field, Value::String(prompt.to_vec()));
        }
    }
}

pub(super) struct Prompts<'a>([PromptIndex<'a>; 2]);

const FIELDS: [&str; 2] = ["firstPrompt", "lastPrompt"];

impl<'a> Prompts<'a> {
    pub(super) fn from_history(history: impl Iterator<Item = &'a Object>) -> Self {
        let mut indexes = <[PromptIndex<'_>; 2]>::default();
        for row in history {
            for (index, field) in indexes.iter_mut().zip(FIELDS) {
                index.observe(row, field);
            }
        }
        Self(indexes)
    }

    pub(super) fn fill(&self, row: &mut Object, has_history: bool) {
        for (index, field) in self.0.iter().zip(FIELDS) {
            index.fill(row, field, has_history);
        }
    }
}
