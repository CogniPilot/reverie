//! The persisted version-one Board schema and the exact bytes admitted for publication.
mod access;
pub mod cards;
mod decisions;
pub mod issue;
mod schema;
pub mod track;
mod validation;

use crate::{
    board_issues::Snapshot,
    js_json::{self, Object, Value},
};
use std::fmt;
use validation::Rule;

#[derive(Debug, PartialEq, Eq)]
pub struct Invalid {
    path: String,
    reason: String,
    capacity: bool,
}

impl Invalid {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            path: String::new(),
            reason: reason.into(),
            capacity: false,
        }
    }

    fn limit(reason: impl Into<String>) -> Self {
        Self {
            capacity: true,
            ..Self::new(reason)
        }
    }

    fn within(mut self, field: &str) -> Self {
        self.path = if self.path.is_empty() {
            field.into()
        } else {
            format!("{field}.{}", self.path)
        };
        self
    }

    pub fn capacity(&self) -> bool {
        self.capacity
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

impl fmt::Display for Invalid {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}: {}", self.path, self.reason)
    }
}

impl std::error::Error for Invalid {}

type Checked<T> = Result<T, Invalid>;

pub struct State {
    rev: u64,
    normalized: Object,
}

impl State {
    pub fn parse(wire: &str) -> Checked<Self> {
        let value = js_json::parse(wire, 128).map_err(|_| Invalid::new("Invalid Board JSON"))?;
        let Value::Object(normalized) = Rule::Object(schema::BOARD).check(&value)? else {
            return Err(Invalid::new("Expected a Board object"));
        };
        let Some(Value::Number(rev)) = normalized.get("rev") else {
            return Err(Invalid::new("Missing Board revision"));
        };
        Ok(Self {
            rev: *rev as u64,
            normalized,
        })
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn into_json(self) -> String {
        let mut json = String::new();
        js_json::stringify(&Value::Object(self.normalized), &mut json);
        json
    }

    pub fn into_issues(mut self) -> Checked<Snapshot> {
        let Some(Value::Array(issues)) = self.normalized.remove_named("issues") else {
            return Err(Invalid::new("Missing Board issues"));
        };
        let Some(Value::Array(milestones)) = self.normalized.get("milestones") else {
            return Err(Invalid::new("Missing Board milestones"));
        };
        Snapshot::from_cards(self.rev, issues, milestones)
            .map_err(|error| Invalid::new(error.message))
    }
}

/// A checked draft retains the original bytes captured before the audit.
pub struct Draft {
    rev: u64,
    wire: String,
}

impl Draft {
    pub fn parse(wire: String) -> Checked<Self> {
        let rev = State::parse(&wire)?.rev();
        Ok(Self { rev, wire })
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn as_str(&self) -> &str {
        &self.wire
    }
}

#[cfg(test)]
mod tests;
