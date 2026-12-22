//! Who makes a Board change, as the authenticated application observes them now.
use crate::{
    board_decisions,
    board_issues::BoardError,
    js_json::{Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

/// The verified owner, or an agent with the Board grants its employee record gives it now.
///
/// The application reads an agent's author again whenever it authorizes, so a grant or a
/// binding that changed while a change waited is applied before the change is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Author {
    /// The verified owner. Everyone else is an agent.
    pub owner: bool,
    /// The audit author: `owner`, the agent's employee, or its session when it has none.
    pub by: String,
    /// The name recorded with a recommendation, a win and a PR record.
    pub name: Vec<u16>,
    /// The agent's session.
    pub session: Option<String>,
    /// The employee the company binds to that session.
    pub member: Option<String>,
    /// The owner, or an agent whose live session is its employee's one session.
    pub current: bool,
    pub may_edit: bool,
    pub may_plan: bool,
    pub may_decide: bool,
}

impl Author {
    pub fn owner(name: Vec<u16>) -> Self {
        Self {
            owner: true,
            by: "owner".into(),
            name,
            session: None,
            member: None,
            current: true,
            may_edit: true,
            may_plan: true,
            may_decide: true,
        }
    }

    /// Planning changes are a board lead's.
    pub fn planning(&self, what: &str) -> Result<()> {
        if self.may_plan {
            return Ok(());
        }
        Err(BoardError::new(
            403,
            format!("Board management permission required to {what}"),
        ))
    }

    /// Decision cards are prepared by whoever the owner lets prepare them.
    pub fn deciding(&self, what: &str) -> Result<()> {
        if self.may_decide {
            return Ok(());
        }
        Err(BoardError::new(
            403,
            format!("Board decision permission required to {what}"),
        ))
    }

    /// Only the owner answers a decision.
    pub fn choosing(&self) -> Result<()> {
        if self.owner {
            return Ok(());
        }
        Err(BoardError::new(
            403,
            "Only the verified owner may choose a decision option",
        ))
    }

    /// An agent changes the Board only as its employee's current session.
    pub(super) fn bound(&self) -> Result<()> {
        if self.current {
            return Ok(());
        }
        Err(BoardError::new(403, "Current employee session required"))
    }

    pub(super) fn by_value(&self) -> Value {
        text(&self.by)
    }

    pub(super) fn decision_actor(&self, id: &str, at: u64) -> board_decisions::Actor {
        board_decisions::Actor::new(self.owner, id, &self.by, &self.name, at)
    }

    /// The audit line's leading fields, in the console's order.
    pub(super) fn audit(&self, at: u64, action: &str) -> Object {
        let mut audit = Object::default();
        audit.set("at", Value::Number(at as f64));
        audit.set("action", text(action));
        audit.set("by", self.by_value());
        if let Some(session) = &self.session {
            audit.set("session", text(session));
        }
        audit
    }
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}
