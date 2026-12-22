//! Shared commands for employee focus, receipts, and chat poll annotations.
mod poll;

pub use poll::PollOptions;

use super::{
    Author, State,
    cards::Prepared,
    schema::{FOCUS, RECEIPTS},
    validation::{TIME, empty_list, empty_string, fields, object, optional},
};
use crate::{
    board_decisions::{self, Actor},
    board_issues::BoardError,
    js_json::{self, Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

pub const AGENTS_PATH: &str = "/api/board/agents/";
pub const POLLS_PATH: &str = "/api/board/polls/";

pub enum Target {
    Focus(String),
    Poll { room: String, message: String },
}

impl Target {
    fn key(&self) -> String {
        match self {
            Self::Focus(member) => member.clone(),
            Self::Poll { room, message } => format!("{room}:{message}"),
        }
    }

    fn collection(&self) -> &'static str {
        match self {
            Self::Focus(_) => "agents",
            Self::Poll { .. } => "pollNotes",
        }
    }

    pub const fn operation(&self) -> &'static str {
        match self {
            Self::Focus(_) => "agent-update",
            Self::Poll { .. } => "poll-note",
        }
    }

    pub fn missing(&self) -> BoardError {
        let message = match self {
            Self::Focus(member) => format!("No member {member}"),
            Self::Poll { room, message } => format!("No poll {message} in room {room}"),
        };
        BoardError::new(404, message)
    }

    fn authorize(&self, admission: &Admission<'_>, write: bool) -> Result<()> {
        if !admission.current {
            return Err(BoardError::new(403, "Current employee session required"));
        }
        match self {
            Self::Focus(member) => {
                if write {
                    authorize_focus(member, admission)?;
                }
                self.check_presence(admission.target_exists)?;
            }
            Self::Poll { .. } => authorize_poll(admission, write)?,
        }
        Ok(())
    }

    pub fn check_presence(&self, present: bool) -> Result<()> {
        if !present || matches!(self, Self::Focus(member) if member == "__proto__") {
            return Err(self.missing());
        }
        Ok(())
    }
}

/// Current facts supplied by the authenticated application.
pub struct Admission<'a> {
    pub current: bool,
    pub member: Option<&'a str>,
    pub may_edit: bool,
    pub may_plan: bool,
    pub may_decide: bool,
    pub target_exists: bool,
    pub session: Option<&'a str>,
    pub room_members: Option<&'a [String]>,
}

/// What the committed company and chat say about a note's target now.
#[derive(Default)]
pub struct Observed {
    /// The employee a focus note names is on the roster.
    pub target_exists: bool,
    /// The sessions seated in the poll's room, when that room is live.
    pub room_members: Option<Vec<String>>,
    /// The poll's options, when its message still carries a poll.
    pub poll: Option<PollOptions>,
}

impl Observed {
    /// A poll keeps the options it had when the change was prepared. Whether the target is
    /// still there is the admission's question, asked again with this observation.
    pub fn verify(&self, before: &Self) -> Result<()> {
        match (&before.poll, &self.poll) {
            (Some(before), Some(now)) => before.verify(now),
            _ => Ok(()),
        }
    }
}

/// Whether `author` may read, or with `write` change, the note at `target`.
pub fn admit(target: &Target, author: &Author, observed: &Observed, write: bool) -> Result<()> {
    let admission = Admission {
        current: author.current,
        member: author.member.as_deref().filter(|_| !author.owner),
        may_edit: author.may_edit,
        may_plan: author.may_plan,
        may_decide: author.may_decide,
        target_exists: observed.target_exists,
        session: author.session.as_deref(),
        room_members: observed.room_members.as_deref(),
    };
    target.authorize(&admission, write)?;
    if matches!(target, Target::Poll { .. }) && observed.poll.is_none() {
        return Err(target.missing());
    }
    Ok(())
}

pub struct Command {
    target: Target,
    input: Object,
    revision: Option<u64>,
}

impl Command {
    pub fn parse(target: Target, wire: &str) -> Result<Self> {
        let raw =
            js_json::parse(wire, 16).map_err(|_| BoardError::new(400, "body: Invalid JSON"))?;
        let raw = match raw {
            Value::Null => Object::default(),
            Value::Object(body) => body,
            _ => return Err(BoardError::new(400, "body: Expected an object")),
        };
        let (input, revision) = input(&target, raw)?;
        Ok(Self {
            target,
            input,
            revision,
        })
    }

    pub const fn target(&self) -> &Target {
        &self.target
    }

    pub const fn expected_revision(&self) -> Option<u64> {
        self.revision
    }

    pub fn records_recommendation(&self) -> bool {
        matches!(self.input.get("recommendation"), Some(Value::Object(_)))
    }

    pub fn authorize(&self, admission: &Admission<'_>, write: bool) -> Result<()> {
        self.target.authorize(admission, write)
    }

    pub fn describe(&self) -> String {
        let mut view = Object::default();
        if let Some(revision) = self.revision {
            view.set("ifRev", Value::Number(revision as f64));
        }
        view.set("key", string(&self.target.key()));
        view.set("detail", Value::Object(self.detail()));
        encode(&Value::Object(view))
    }

    pub fn apply(&self, current: &str, actor: &str, poll: Option<&PollOptions>) -> Result<String> {
        let current = js_json::parse(current, 16).map_err(|_| BoardError::unavailable())?;
        let actor = Actor::parse(actor).map_err(|_| BoardError::unavailable())?;
        self.change(&current, &actor, poll)
            .map(|item| encode(&item))
    }

    pub fn read(current: &str, revision: u64) -> Result<String> {
        let item = js_json::parse(current, 16).map_err(|_| BoardError::unavailable())?;
        Ok(receipt(&item, revision))
    }

    fn change(&self, current: &Value, actor: &Actor, poll: Option<&PollOptions>) -> Result<Value> {
        let mut item = match current {
            Value::Null => Object::default(),
            Value::Object(item) => item.clone(),
            _ => return Err(BoardError::unavailable()),
        };
        match self.target {
            Target::Focus(_) => self.focus(&mut item),
            Target::Poll { .. } => {
                let poll = poll.ok_or_else(|| self.target.missing())?;
                poll.check_recommendation(&self.input)?;
                board_decisions::apply_note(&mut item, &self.input, actor);
                poll.normalize(&mut item);
            }
        }
        actor.stamp(&mut item);
        Ok(Value::Object(item))
    }

    fn focus(&self, note: &mut Object) {
        for (key, default) in [("focus", empty_string()), ("receipts", empty_list())] {
            let value = self.input.get(key).or_else(|| note.get(key));
            note.set(key, value.cloned().unwrap_or(default));
        }
    }

    fn detail(&self) -> Object {
        let mut detail = self.input.clone();
        match &self.target {
            Target::Focus(member) => detail.set("member", string(member)),
            Target::Poll { room, message } => {
                detail.set("roomId", string(room));
                detail.set("messageId", string(message));
            }
        }
        detail
    }
}

fn authorize_focus(member: &str, admission: &Admission<'_>) -> Result<()> {
    if !admission.may_edit {
        return Err(BoardError::new(
            403,
            "Board issue editing permission required",
        ));
    }
    if !admission.may_plan && admission.member != Some(member) {
        return Err(BoardError::new(403, "A member sets only its own focus"));
    }
    Ok(())
}

fn authorize_poll(admission: &Admission<'_>, write: bool) -> Result<()> {
    if write && !admission.may_decide {
        return Err(BoardError::new(
            403,
            "Board decision permission required to annotate a poll",
        ));
    }
    if let Some(session) = admission.session
        && !admission
            .room_members
            .is_some_and(|members| members.iter().any(|member| member == session))
    {
        return Err(BoardError::new(
            403,
            "Current poll room membership required",
        ));
    }
    Ok(())
}

fn input(target: &Target, mut value: Object) -> Result<(Object, Option<u64>)> {
    let revision = match value.remove_named("ifRev") {
        Some(value) => match TIME.check(&value) {
            Ok(Value::Number(revision)) => Some(revision as u64),
            _ => {
                return Err(BoardError::new(
                    400,
                    "ifRev: expected a nonnegative safe integer",
                ));
            }
        },
        None => None,
    };
    let note = match target {
        Target::Focus(_) => focus_input(value)?,
        Target::Poll { .. } => {
            board_decisions::schema::only(
                &value,
                &["summary", "tradeoff", "recommendation"],
                "body",
            )
            .map_err(decision_problem)?;
            board_decisions::schema::note(&value, true).map_err(decision_problem)?
        }
    };
    Ok((note, revision))
}

fn focus_input(value: Object) -> Result<Object> {
    let normalized = object(
        &Value::Object(value),
        &[optional("focus", FOCUS), optional("receipts", RECEIPTS)],
    )
    .map_err(|error| BoardError::new(400, error.to_string()))?;
    fields(&normalized)
        .cloned()
        .map_err(|_| BoardError::unavailable())
}

impl State {
    pub fn read_note(&self, target: &Target) -> Result<String> {
        Ok(receipt(self.note(target)?, self.rev))
    }

    /// Authorize and apply a note command for `author` at the target as `observed`.
    pub fn prepare_note(
        mut self,
        command: &Command,
        author: &Author,
        at: u64,
        revision: u64,
        observed: &Observed,
    ) -> Result<Prepared> {
        admit(&command.target, author, observed, true)?;
        let key = command.target.key();
        let actor = author.decision_actor(&key, at);
        let poll = observed.poll.as_ref();
        let item = command.change(self.note(&command.target)?, &actor, poll)?;
        let Some(Value::Object(notes)) = self.normalized.get_mut(command.target.collection())
        else {
            return Err(BoardError::unavailable());
        };
        notes.set(&key, item.clone());
        let action = format!("board-{}", command.target.operation());
        self.finish_change(item, &action, command.detail(), author, at, revision)
    }

    fn note(&self, target: &Target) -> Result<&Value> {
        match self.normalized.get(target.collection()) {
            Some(Value::Object(notes)) => Ok(notes.get(&target.key()).unwrap_or(&Value::Null)),
            _ => Err(BoardError::unavailable()),
        }
    }
}

fn receipt(item: &Value, revision: u64) -> String {
    format!(r#"{{"rev":{revision},"item":{}}}"#, encode(item))
}

fn decision_problem(error: board_decisions::Problem) -> BoardError {
    BoardError::new(error.status, error.message)
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn encode(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}
