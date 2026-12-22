//! Commands for the Board's milestones, wins, blockers and timeline marks.
mod input;

use super::{Author, State, cards::Prepared};
use crate::{
    board_issues::BoardError,
    js_json::{self, Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

#[derive(Clone, Copy)]
pub enum Collection {
    Milestones,
    Wins,
    Blockers,
    Marks,
}

impl Collection {
    pub const fn path(self) -> &'static str {
        match self {
            Self::Milestones => "/api/board/milestones",
            Self::Wins => "/api/board/wins",
            Self::Blockers => "/api/board/blockers",
            Self::Marks => "/api/board/marks",
        }
    }

    pub fn at_path(path: &str) -> Option<Self> {
        [Self::Milestones, Self::Wins, Self::Blockers, Self::Marks]
            .into_iter()
            .find(|collection| collection.path() == path)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Milestones => "milestones",
            Self::Wins => "wins",
            Self::Blockers => "blockers",
            Self::Marks => "marks",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    AddMilestone,
    EditMilestone,
    RecordWin,
    AddBlocker,
    ClearBlocker,
    SetMarks,
}

impl Kind {
    pub const fn operation(self) -> &'static str {
        match self {
            Self::AddMilestone => "milestone-add",
            Self::EditMilestone => "milestone-update",
            Self::RecordWin => "win-add",
            Self::AddBlocker => "blocker-add",
            Self::ClearBlocker => "blocker-clear",
            Self::SetMarks => "marks-set",
        }
    }

    pub fn named(name: &str) -> Result<Self> {
        [
            Self::AddMilestone,
            Self::EditMilestone,
            Self::RecordWin,
            Self::AddBlocker,
            Self::ClearBlocker,
            Self::SetMarks,
        ]
        .into_iter()
        .find(|kind| kind.operation() == name)
        .ok_or_else(|| BoardError::new(400, "Unknown Board entry command"))
    }

    pub const fn collection(self) -> Collection {
        match self {
            Self::AddMilestone | Self::EditMilestone => Collection::Milestones,
            Self::RecordWin => Collection::Wins,
            Self::AddBlocker | Self::ClearBlocker => Collection::Blockers,
            Self::SetMarks => Collection::Marks,
        }
    }

    pub const fn id_prefix(self) -> Option<char> {
        match self {
            Self::AddMilestone => Some('m'),
            Self::RecordWin => Some('w'),
            Self::AddBlocker => Some('b'),
            _ => None,
        }
    }

    /// What a planning change does, in the words of its refusal. A win is every member's.
    pub const fn planning(self) -> Option<&'static str> {
        match self {
            Self::AddMilestone => Some("add a milestone"),
            Self::EditMilestone => Some("change a milestone"),
            Self::RecordWin => None,
            Self::AddBlocker => Some("add a blocker"),
            Self::ClearBlocker => Some("clear blockers"),
            Self::SetMarks => Some("set timeline marks"),
        }
    }

    pub const fn targets_collection(self) -> bool {
        matches!(self, Self::SetMarks)
    }
}

/// Trusted observations from the authenticated application, never the request body.
pub struct Actor<'a> {
    pub by: &'a str,
    pub name: &'a str,
    pub owner: bool,
    pub may_plan: bool,
}

pub struct Admission<'a> {
    pub current: bool,
    pub may_edit: bool,
    pub may_plan: bool,
    pub name: &'a str,
}

pub struct Command {
    kind: Kind,
    input: Object,
    revision: Option<u64>,
}

impl Command {
    pub fn parse(kind: Kind, wire: &str) -> Result<Self> {
        let (input, revision) = input::parse(kind, wire)?;
        Ok(Self {
            kind,
            input,
            revision,
        })
    }

    pub const fn kind(&self) -> Kind {
        self.kind
    }

    pub const fn expected_revision(&self) -> Option<u64> {
        self.revision
    }

    fn author(&self, actor: &Actor<'_>) -> Value {
        let supplied = self.input.get("who");
        let supplied_nonempty = matches!(supplied, Some(Value::String(who)) if !who.is_empty());
        if (actor.owner || (actor.may_plan && supplied_nonempty))
            && let Some(who) = supplied
        {
            return who.clone();
        }
        text(if actor.owner { "owner" } else { actor.name })
    }

    pub fn authorize(&self, actor: &Actor<'_>, admission: &Admission<'_>) -> Result<()> {
        if !admission.current {
            return Err(BoardError::new(403, "Current employee session required"));
        }
        if matches!(self.kind, Kind::RecordWin) {
            if !admission.may_edit {
                return Err(BoardError::new(
                    403,
                    "Board issue editing permission required",
                ));
            }
            if !admission.may_plan && self.author(actor) != text(admission.name) {
                return Err(BoardError::new(403, "A member records only its own wins"));
            }
        } else if !admission.may_plan {
            return Err(BoardError::new(
                403,
                "Board management permission required to manage the board",
            ));
        }
        Ok(())
    }

    fn detail(&self, id: &str, actor: &Actor<'_>) -> Object {
        let mut detail = Object::default();
        if self.kind.targets_collection() {
            let count = match self.input.get("marks") {
                Some(Value::Array(marks)) => marks.len(),
                _ => 0,
            };
            detail.set("count", Value::Number(count as f64));
            return detail;
        }
        detail.set("id", text(id));
        for (key, value) in self.input.entries() {
            if !matches!(self.kind, Kind::AddBlocker | Kind::RecordWin)
                || !key.iter().copied().eq("who".encode_utf16())
            {
                detail.insert(key.clone(), value.clone());
            }
        }
        if matches!(self.kind, Kind::RecordWin) {
            detail.set("who", self.author(actor));
        }
        detail
    }

    pub fn describe(&self, id: &str, actor: &Actor<'_>) -> String {
        let mut view = Object::default();
        view.set("operation", text(self.kind.operation()));
        view.set("collection", text(self.kind.collection().name()));
        if let Some(revision) = self.revision {
            view.set("ifRev", Value::Number(revision as f64));
        }
        view.set("detail", Value::Object(self.detail(id, actor)));
        encode(&Value::Object(view))
    }

    pub fn apply(&self, wire: &str, id: &str, actor: &Actor<'_>, at: u64) -> Result<String> {
        let mut entries = js_json::parse(wire, 64).map_err(|_| BoardError::unavailable())?;
        let item = self.change(&mut entries, id, actor, at)?;
        let mut view = Object::default();
        view.set("entries", entries);
        view.set("item", item);
        Ok(encode(&Value::Object(view)))
    }

    fn change(&self, value: &mut Value, id: &str, actor: &Actor<'_>, at: u64) -> Result<Value> {
        let Value::Array(rows) = value else {
            return Err(BoardError::unavailable());
        };
        match self.kind {
            Kind::SetMarks => {
                let next = self
                    .input
                    .get("marks")
                    .ok_or_else(BoardError::unavailable)?;
                *value = next.clone();
                Ok(next.clone())
            }
            Kind::ClearBlocker => clear(rows, id, actor.by, at),
            Kind::EditMilestone => self.edit_milestone(rows, id, at),
            _ => {
                let item = self.create(id, actor, at);
                rows.push(item.clone());
                Ok(item)
            }
        }
    }

    fn create(&self, id: &str, actor: &Actor<'_>, at: u64) -> Value {
        let mut row = self.input.clone();
        row.set("id", text(id));
        let stamp = Value::Number(at as f64);
        match self.kind {
            Kind::RecordWin => {
                row.set("who", self.author(actor));
                row.set("at", stamp);
            }
            Kind::AddBlocker => row.set("since", stamp),
            _ => {
                row.set("createdAt", stamp.clone());
                row.set("updatedAt", stamp);
            }
        }
        Value::Object(row)
    }

    fn edit_milestone(&self, rows: &mut [Value], id: &str, at: u64) -> Result<Value> {
        let row = find(rows, "milestone", id)?;
        for (key, value) in self.input.entries() {
            row.insert(key.clone(), value.clone());
        }
        row.set("updatedAt", Value::Number(at as f64));
        Ok(Value::Object(row.clone()))
    }
}

fn clear(rows: &mut [Value], id: &str, actor: &str, at: u64) -> Result<Value> {
    let row = find(rows, "blocker", id)?;
    if matches!(row.get("clearedAt"), Some(Value::Number(at)) if *at != 0.0) {
        return Err(BoardError::new(409, format!("{id} is already cleared")));
    }
    row.set("clearedAt", Value::Number(at as f64));
    row.set("clearedBy", text(actor));
    Ok(Value::Object(row.clone()))
}

fn find<'a>(rows: &'a mut [Value], kind: &str, id: &str) -> Result<&'a mut Object> {
    let key = text(id);
    rows.iter_mut()
        .find_map(|row| match row {
            Value::Object(row) if row.get("id") == Some(&key) => Some(row),
            _ => None,
        })
        .ok_or_else(|| BoardError::new(404, format!("No {kind} {id}")))
}

impl State {
    pub fn read_entries(&self, collection: Collection) -> Result<String> {
        let entries = self
            .normalized
            .get(collection.name())
            .ok_or_else(BoardError::unavailable)?;
        Ok(format!(
            r#"{{"rev":{},"entries":{}}}"#,
            self.rev,
            encode(entries)
        ))
    }

    /// Authorize and apply an entry command for `author`.
    pub fn prepare_entry(
        mut self,
        command: &Command,
        id: &str,
        author: &Author,
        at: u64,
        revision: u64,
    ) -> Result<Prepared> {
        admit(command, author)?;
        let name = String::from_utf16_lossy(&author.name);
        let actor = actor(author, &name);
        let entries = self
            .normalized
            .get_mut(command.kind.collection().name())
            .ok_or_else(BoardError::unavailable)?;
        let item = command.change(entries, id, &actor, at)?;
        let action = format!("board-{}", command.kind.operation());
        let detail = command.detail(id, &actor);
        self.finish_change(item, &action, detail, author, at, revision)
    }
}

fn actor<'a>(author: &'a Author, name: &'a str) -> Actor<'a> {
    Actor {
        by: &author.by,
        name,
        owner: author.owner,
        may_plan: author.may_plan,
    }
}

/// Whether `author` may make this entry change now. The service asks again after the audit.
pub fn admit(command: &Command, author: &Author) -> Result<()> {
    let name = String::from_utf16_lossy(&author.name);
    let admission = Admission {
        current: author.current,
        may_edit: author.may_edit,
        may_plan: author.may_plan,
        name: &name,
    };
    command.authorize(&actor(author, &name), &admission)
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn encode(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}
