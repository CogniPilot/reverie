//! The Board card command shared by the standalone HTTP and paired transports.
use super::{Draft, State, issue, track};
use crate::{
    board_issues::{BoardError, valid_id},
    js_json::{self, Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Create,
    Edit,
    Track,
}

enum Input {
    Issue(issue::Command),
    Track(track::Command),
}

pub struct Command {
    kind: Kind,
    input: Input,
}

impl Command {
    pub fn parse(kind: Kind, wire: &str, may_plan: bool) -> Result<Self> {
        let input = match kind {
            Kind::Create => {
                Input::Issue(issue::Command::parse(issue::Kind::Create, wire, may_plan)?)
            }
            Kind::Edit => Input::Issue(issue::Command::parse(issue::Kind::Edit, wire, may_plan)?),
            Kind::Track => Input::Track(track::Command::parse(wire)?),
        };
        Ok(Self { kind, input })
    }

    pub fn expected_revision(&self) -> Option<u64> {
        let input = self.input();
        let Some(Value::Number(rev)) = input.get("ifRev") else {
            return None;
        };
        Some(*rev as u64)
    }

    pub fn fields(&self) -> String {
        encode(&Value::Object(self.input()))
    }

    pub fn detail(&self, id: &str) -> String {
        encode(&Value::Object(self.audit_detail(id)))
    }

    pub fn creates(&self) -> bool {
        self.kind == Kind::Create
    }

    pub fn records_track(&self) -> bool {
        self.kind == Kind::Track
    }

    pub fn authorize(&self, observations: &str) -> Result<()> {
        match &self.input {
            Input::Issue(command) => command.authorize(observations),
            Input::Track(command) => command.authorize(observations),
        }
    }

    /// The paired transport supplies the current card or track and its trusted observations.
    pub fn apply(&self, current: &str, observations: &str) -> Result<String> {
        match &self.input {
            Input::Issue(command) => command.apply(current, observations),
            Input::Track(command) => command.apply(current, observations),
        }
    }

    fn input(&self) -> Object {
        match &self.input {
            Input::Issue(command) => command.input().clone(),
            Input::Track(command) => command.input(),
        }
    }

    fn audit_detail(&self, id: &str) -> Object {
        let mut detail = Object::default();
        detail.set("id", text(id));
        let input = self.input();
        for (key, value) in input.entries() {
            if skip_detail(self.kind, key) {
                continue;
            }
            detail.insert(key.clone(), value.clone());
        }
        detail
    }

    fn action(&self) -> &'static str {
        match self.kind {
            Kind::Create => "board-issue-add",
            Kind::Edit => "board-issue-update",
            Kind::Track => "board-issue-track",
        }
    }
}

fn skip_detail(kind: Kind, key: &[u16]) -> bool {
    let named = |name: &str| key.iter().copied().eq(name.encode_utf16());
    named("ifRev") || (kind == Kind::Create && !named("title") && !named("status"))
}

pub struct Prepared {
    pub draft: Draft,
    pub receipt: String,
    pub audit: String,
}

impl State {
    pub fn empty() -> Self {
        let mut normalized = Object::default();
        normalized.set("version", Value::Number(1.0));
        normalized.set("rev", Value::Number(0.0));
        for field in [
            "issues",
            "milestones",
            "wins",
            "blockers",
            "decisions",
            "marks",
        ] {
            normalized.set(field, Value::Array(Vec::new()));
        }
        for field in ["agents", "plans", "pollNotes"] {
            normalized.set(field, Value::Object(Object::default()));
        }
        Self { rev: 0, normalized }
    }

    /// The service checks the primary owner's current credential around audit and publication.
    pub fn prepare_owner_card(
        mut self,
        command: &Command,
        id: &str,
        name: &[u16],
        at: u64,
        revision: u64,
    ) -> Result<Prepared> {
        if !valid_id(id) {
            return Err(BoardError::new(
                400,
                "id: An id is 1-64 letters, digits or _ . : -",
            ));
        }
        let item = self.change_card(command, id, name, at)?;
        self.finish_owner_change(
            item,
            command.action(),
            command.audit_detail(id),
            at,
            revision,
        )
    }

    pub(super) fn finish_owner_change(
        mut self,
        item: Value,
        action: &str,
        detail: Object,
        at: u64,
        revision: u64,
    ) -> Result<Prepared> {
        self.normalized.set("rev", Value::Number(revision as f64));
        let draft = Draft::parse(self.into_json()).map_err(|error| {
            let status = if error.capacity() { 409 } else { 400 };
            BoardError::new(status, error.to_string())
        })?;
        let receipt = format!(r#"{{"rev":{revision},"item":{}}}"#, encode(&item));
        let mut audit = Object::default();
        audit.set("at", Value::Number(at as f64));
        audit.set("action", text(action));
        audit.set("by", text("owner"));
        for (key, value) in detail.entries() {
            audit.insert(key.clone(), value.clone());
        }
        Ok(Prepared {
            draft,
            receipt,
            audit: encode(&Value::Object(audit)),
        })
    }

    fn change_card(&mut self, command: &Command, id: &str, name: &[u16], at: u64) -> Result<Value> {
        let mut observed = issue_observations(&self.normalized, id, at)?;
        let Some(Value::Array(issues)) = self.normalized.get_mut("issues") else {
            return Err(BoardError::unavailable());
        };
        let key = text(id);
        let index = issues.iter().position(|card| key_of(card) == Some(&key));
        let prior = index.and_then(|index| match &issues[index] {
            Value::Object(card) => Some(card.clone()),
            _ => None,
        });
        let item = match &command.input {
            Input::Issue(command) => command.apply_card(prior, &observed)?,
            Input::Track(command) => {
                let mut card =
                    prior.ok_or_else(|| BoardError::new(404, format!("No issue {id}")))?;
                let track = command.apply_card(card.remove_named("track"), name, at)?;
                card.set("track", track);
                card.set(
                    "updatedAt",
                    observed
                        .remove_named("at")
                        .ok_or_else(BoardError::unavailable)?,
                );
                Value::Object(card)
            }
        };
        if let Some(index) = index {
            issues[index] = item.clone();
        } else {
            issues.push(item.clone());
        }
        Ok(item)
    }
}

fn issue_observations(board: &Object, id: &str, at: u64) -> Result<Object> {
    let Some(Value::Array(milestones)) = board.get("milestones") else {
        return Err(BoardError::unavailable());
    };
    let mut observed = Object::default();
    observed.set("id", text(id));
    observed.set("at", Value::Number(at as f64));
    observed.set("by", text("owner"));
    observed.set(
        "milestones",
        Value::Array(milestones.iter().filter_map(key_of).cloned().collect()),
    );
    Ok(observed)
}

fn key_of(item: &Value) -> Option<&Value> {
    let Value::Object(item) = item else {
        return None;
    };
    item.get("id")
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn encode(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}
