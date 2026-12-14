//! Board issue commands. The caller supplies current authorization observations.
mod input;

use super::{
    Invalid,
    schema::ISSUE,
    validation::{Rule, TIME, fields, units},
};
use crate::{
    board_issues::{BoardError, valid_id},
    js_json::{self, Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Create,
    Edit,
}

pub struct Command {
    kind: Kind,
    fields: Object,
}

impl Command {
    pub fn parse(kind: Kind, wire: &str, may_plan: bool) -> Result<Self> {
        let mut fields = input::parse(kind, wire)?;
        if kind == Kind::Create {
            let status = initial_status(&fields, may_plan);
            fields.set("status", status);
        }
        Ok(Self { kind, fields })
    }

    pub fn fields(&self) -> String {
        encode(&Value::Object(self.fields.clone()))
    }

    /// Re-evaluate these same rules around the asynchronous audit.
    pub fn authorize(&self, observations: &str) -> Result<()> {
        let caller = parse_object(observations)?;
        if !observed(&caller, "bound") {
            return Err(BoardError::new(403, "Current employee session required"));
        }
        if !observed(&caller, "edit") {
            return Err(BoardError::new(
                403,
                "Board issue editing permission required",
            ));
        }
        if observed(&caller, "manage") {
            return Ok(());
        }
        match self.kind {
            Kind::Create if !named(self.fields.get("status"), "triage") => Err(BoardError::new(
                403,
                "Board management permission required to plan an issue",
            )),
            Kind::Edit if !self.is_assignee(&caller) => Err(BoardError::new(
                403,
                "A member edits only its own assigned issues",
            )),
            _ => Ok(()),
        }
    }

    fn is_assignee(&self, caller: &Object) -> bool {
        let member = caller.get("member").and_then(|value| units(value).ok());
        let assigned = caller.get("assigned");
        member.is_some_and(|member| !member.is_empty())
            && caller.get("member") == assigned
            && self
                .fields
                .get("owner")
                .is_none_or(|owner| Some(owner) == assigned)
    }

    /// Produce a replacement card. Publication still requires the audited Board revision.
    pub fn apply(&self, current: &str, observations: &str) -> Result<String> {
        let observed = parse_object(observations)?;
        let stamp = Stamp::parse(&observed)?;
        let item = match self.kind {
            Kind::Create if current == "null" => self.create(&stamp)?,
            Kind::Create => return Err(BoardError::new(409, format!("Issue {} exists", stamp.id))),
            Kind::Edit if current == "null" => {
                return Err(BoardError::new(404, format!("No issue {}", stamp.id)));
            }
            Kind::Edit => self.edit(parse_object(current)?, &stamp)?,
        };
        Ok(encode(&item))
    }

    fn create(&self, stamp: &Stamp<'_>) -> Result<Value> {
        if !valid_id(&stamp.id) {
            return Err(BoardError::unavailable());
        }
        let mut card = self.fields.clone();
        card.remove_named("ifRev");
        for field in ["owner", "reason"] {
            if !nonempty(card.get(field)) {
                card.remove_named(field);
            }
        }
        card.set("id", stamp.id_value.clone());
        card.set("requester", stamp.actor.clone());
        card.set("createdAt", stamp.at.clone());
        card.set("updatedAt", stamp.at.clone());
        stamp_done(&mut card, false, stamp.at);
        check_issue(&card, stamp.milestones)?;
        Rule::Object(ISSUE)
            .check(&Value::Object(card))
            .map_err(draft_problem)
    }

    fn edit(&self, mut card: Object, stamp: &Stamp<'_>) -> Result<Value> {
        if card.get("id") != Some(stamp.id_value) {
            return Err(BoardError::unavailable());
        }
        let was_done = named(card.get("status"), "done");
        for (key, value) in self.fields.entries() {
            if !key_is(key, "ifRev") && !key_is(key, "owner") {
                card.insert(key.clone(), value.clone());
            }
        }
        card.set("updatedAt", stamp.at.clone());
        match self.fields.get("owner") {
            Some(Value::Null) => {
                card.remove_named("owner");
            }
            Some(owner) => card.set("owner", owner.clone()),
            None => {}
        }
        stamp_done(&mut card, was_done, stamp.at);
        check_issue(&card, stamp.milestones)?;
        Ok(Value::Object(card))
    }
}

struct Stamp<'a> {
    id: String,
    id_value: &'a Value,
    actor: &'a Value,
    at: &'a Value,
    milestones: &'a [Value],
}

impl<'a> Stamp<'a> {
    fn parse(input: &'a Object) -> Result<Self> {
        let (Some(id), Some(actor @ Value::String(_)), Some(at), Some(Value::Array(milestones))) = (
            input.get("id"),
            input.get("by"),
            input.get("at"),
            input.get("milestones"),
        ) else {
            return Err(BoardError::unavailable());
        };
        TIME.check(at).map_err(|_| BoardError::unavailable())?;
        let id_value = units(id).map_err(|_| BoardError::unavailable())?;
        Ok(Self {
            id: String::from_utf16_lossy(id_value),
            id_value: id,
            actor,
            at,
            milestones,
        })
    }
}

fn initial_status(input: &Object, may_plan: bool) -> Value {
    if !may_plan {
        return text("triage");
    }
    input.get("status").cloned().unwrap_or_else(|| {
        text(if nonempty(input.get("owner")) {
            "todo"
        } else {
            "triage"
        })
    })
}

fn check_issue(card: &Object, milestones: &[Value]) -> Result<()> {
    let status = card.get("status");
    if !nonempty(card.get("reason")) {
        for required in ["blocked", "wontdo"] {
            if named(status, required) {
                return Err(BoardError::new(
                    400,
                    format!("An issue moved to {required} needs a reason"),
                ));
            }
        }
    }
    if let Some(id) = card.get("milestoneId")
        && !milestones.contains(id)
    {
        let id = units(id).map_err(|_| BoardError::unavailable())?;
        return Err(BoardError::new(
            400,
            format!("No milestone {}", String::from_utf16_lossy(id)),
        ));
    }
    if matches!((card.get("start"), card.get("end")), (Some(Value::Number(start)), Some(Value::Number(end))) if end < start)
    {
        return Err(BoardError::new(400, "end is before start"));
    }
    Ok(())
}

fn stamp_done(card: &mut Object, was_done: bool, at: &Value) {
    if named(card.get("status"), "done") {
        if !was_done {
            card.set("doneAt", at.clone());
        }
    } else {
        card.remove_named("doneAt");
    }
}

fn observed(caller: &Object, field: &str) -> bool {
    caller.get(field) == Some(&Value::Bool(true))
}

fn named(value: Option<&Value>, label: &str) -> bool {
    value
        .and_then(|value| units(value).ok())
        .is_some_and(|value| key_is(value, label))
}

fn nonempty(value: Option<&Value>) -> bool {
    value
        .and_then(|value| units(value).ok())
        .is_some_and(|value| !value.is_empty())
}

fn key_is(key: &[u16], label: &str) -> bool {
    key.iter().copied().eq(label.encode_utf16())
}

fn text(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

fn parse_object(wire: &str) -> Result<Object> {
    let Value::Object(object) = js_json::parse(wire, 16).map_err(|_| BoardError::unavailable())?
    else {
        return Err(BoardError::unavailable());
    };
    Ok(object)
}

fn draft_problem(error: Invalid) -> BoardError {
    if error.capacity() {
        BoardError::new(
            409,
            format!("The board is full at {}; nothing was written", error.path()),
        )
    } else {
        BoardError::new(400, format!("Invalid board change: {error}"))
    }
}

fn encode(value: &Value) -> String {
    let mut output = String::new();
    js_json::stringify(value, &mut output);
    output
}

#[cfg(test)]
mod tests;
