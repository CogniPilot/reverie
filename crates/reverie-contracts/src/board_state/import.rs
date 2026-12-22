//! Derive and apply Board imports for the installed and standalone Office.
mod content;
mod input;
mod merge;
mod schedule;
#[cfg(test)]
mod tests;
mod time;

use super::{Author, State, cards::Prepared, validation::TIME};
use crate::{
    board_decisions,
    board_issues::BoardError,
    js_json::{self, Object, Value},
};
use content::Content;
use input::parse;
use reverie_core::chat_message::lowercase;
use schedule::Schedule;
use std::collections::{HashMap, HashSet};
use time::Calendar;

pub const PATH: &str = "/api/board/import";
pub const MAX_BYTES: usize = 1024 * 1024;
type Result<T> = std::result::Result<T, BoardError>;

pub struct Request {
    schedule: Option<Object>,
    content: Option<Object>,
    revision: Option<u64>,
    dry_run: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Context {
    zone: String,
    employees: HashMap<Vec<u16>, Vec<u16>>,
}

/// Current, trusted grants supplied by the authenticated listener.
pub struct Authority {
    pub current: bool,
    pub may_plan: bool,
    pub may_decide: bool,
    pub structured: bool,
}

pub struct Plan {
    request: RequestMode,
    context: Context,
    schedule: Option<Schedule>,
    content: Option<Content>,
    summary: Object,
}

struct RequestMode {
    revision: Option<u64>,
    dry_run: bool,
    decisions: bool,
}

impl Context {
    pub fn parse(wire: &str) -> Result<Self> {
        let context = parse(wire, "company").map_err(|_| BoardError::unavailable())?;
        let zone = String::from_utf16(input::string_field(&context, "timeZone")?)
            .map_err(|_| BoardError::unavailable())?;
        let mut employees = HashMap::new();
        for row in input::rows(&context, "roster")? {
            let employee = input::object(row, "employee")?;
            let name = input::string_field(employee, "name")?;
            let id = input::string_field(employee, "id")?;
            employees.insert(lowercase(name), id.to_vec());
        }
        Ok(Self { zone, employees })
    }

    fn employee(&self, name: &[u16]) -> Option<&[u16]> {
        let name = reverie_core::chat_message::trim(name);
        self.employees
            .get(&lowercase(name))
            .map(Vec::as_slice)
            .filter(|id| !id.is_empty())
    }

    pub fn verify(&self, observed: &Self) -> Result<()> {
        if self != observed {
            return Err(BoardError::new(
                409,
                "Company names or timezone changed. Review the import again.",
            ));
        }
        Ok(())
    }
}

impl Authority {
    pub const fn owner(structured: bool) -> Self {
        Self {
            current: true,
            may_plan: true,
            may_decide: true,
            structured,
        }
    }
    /// The grants `author` holds now.
    pub const fn of(author: &Author, structured: bool) -> Self {
        Self {
            current: author.current,
            may_plan: author.may_plan,
            may_decide: author.may_decide,
            structured,
        }
    }

    pub fn planning(&self) -> Result<()> {
        if !self.current {
            return Err(BoardError::new(403, "Current employee session required"));
        }
        if !self.may_plan {
            return Err(BoardError::new(
                403,
                "Board management permission required to import",
            ));
        }
        Ok(())
    }

    fn authorize(&self, decisions: bool) -> Result<()> {
        self.planning()?;
        if decisions && !self.may_decide {
            return Err(BoardError::new(
                403,
                "Board decision permission required to import decision cards",
            ));
        }
        if decisions && !self.structured {
            return Err(BoardError::new(
                503,
                "Structured decision writes are disabled; saved answers are preserved",
            ));
        }
        Ok(())
    }
}

impl Request {
    pub fn parse(wire: &str) -> Result<Self> {
        let mut body = parse(wire, "body")?;
        board_decisions::schema::only(&body, &["content", "schedule", "dryRun", "ifRev"], "body")
            .map_err(decision_problem)?;
        let revision = body.get("ifRev").map(import_revision).transpose()?;
        let dry_run = match body.get("dryRun") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            _ => return Err(BoardError::new(400, "dryRun: Expected a boolean")),
        };
        let content = input::take_object(&mut body, "content")?;
        let schedule = input::take_object(&mut body, "schedule")?;
        if content.is_none() && schedule.is_none() {
            return Err(BoardError::new(400, "Give content and/or schedule"));
        }
        Ok(Self {
            schedule,
            content,
            revision,
            dry_run,
        })
    }

    pub const fn dry_run(&self) -> bool {
        self.dry_run
    }

    pub const fn expected_revision(&self) -> Option<u64> {
        self.revision
    }

    pub fn plan(&self, context: Context, by: &str, at: u64, authority: &Authority) -> Result<Plan> {
        authority.planning()?;
        let decisions = self
            .content
            .as_ref()
            .map(|content| input::rows(content, "decisions"))
            .transpose()?
            .is_some_and(|decisions| !decisions.is_empty());
        authority.authorize(decisions)?;
        let calendar = Calendar::new(&context.zone);
        let schedule = self
            .schedule
            .as_ref()
            .map(|input| Schedule::parse(input, &context, &calendar, at))
            .transpose()?;
        let content = self
            .content
            .as_ref()
            .map(|input| Content::parse(input, &context, &calendar, by, at))
            .transpose()?;
        let summary = summary(schedule.as_ref(), content.as_ref());
        let request = RequestMode {
            revision: self.revision,
            dry_run: self.dry_run,
            decisions,
        };
        Ok(Plan {
            request,
            context,
            schedule,
            content,
            summary,
        })
    }
}

impl Plan {
    pub fn authorize(&self, context: &Context, authority: &Authority) -> Result<()> {
        authority.authorize(self.request.decisions)?;
        self.context.verify(context)
    }

    pub fn describe(&self) -> String {
        let mut response = Object::default();
        response.set("dryRun", Value::Bool(self.request.dry_run));
        if let Some(revision) = self.request.revision {
            response.set("ifRev", Value::Number(revision as f64));
        }
        response.set("detail", Value::Object(self.summary.clone()));
        encode(&Value::Object(response))
    }

    pub fn preview(&self, mut state: State) -> Result<String> {
        let revision = state.rev();
        self.change(&mut state)?;
        State::parse(&state.into_json()).map_err(invalid_board)?;
        Ok(format!(
            r#"{{"rev":{revision},"item":{},"dryRun":true}}"#,
            encode(&Value::Object(self.summary.clone()))
        ))
    }

    pub fn apply(&self, mut state: State) -> Result<String> {
        self.change(&mut state)?;
        Ok(state.into_json())
    }

    pub fn prepare(
        &self,
        mut state: State,
        author: &Author,
        at: u64,
        revision: u64,
    ) -> Result<Prepared> {
        self.change(&mut state)?;
        state.finish_change(
            Value::Object(self.summary.clone()),
            "board-import",
            self.summary.clone(),
            author,
            at,
            revision,
        )
    }
}

fn summary(schedule: Option<&Schedule>, content: Option<&Content>) -> Object {
    let mut summary = Object::default();
    for (name, len) in [
        ("issues", schedule.map_or(0, |plan| plan.issues.len())),
        ("marks", schedule.map_or(0, |plan| plan.marks.len())),
        ("wins", content.map_or(0, |plan| plan.wins.len())),
        ("blockers", content.map_or(0, |plan| plan.blockers.len())),
        ("decisions", content.map_or(0, |plan| plan.decisions.len())),
        ("agents", content.map_or(0, |plan| plan.agents.len())),
        ("plans", content.map_or(0, |plan| plan.plans.len())),
    ] {
        summary.set(name, Value::Number(len as f64));
    }
    let names = content
        .into_iter()
        .flat_map(|content| &content.unmatched)
        .chain(
            schedule
                .into_iter()
                .flat_map(|schedule| &schedule.unmatched),
        );
    let mut seen = HashSet::new();
    let unmatched = names
        .filter(|name| seen.insert(name.as_slice()))
        .cloned()
        .map(Value::String)
        .collect();
    summary.set("unmatched", Value::Array(unmatched));
    summary
}

fn import_revision(value: &Value) -> Result<u64> {
    match TIME.check(value) {
        Ok(Value::Number(number)) => Ok(number as u64),
        _ => Err(BoardError::new(
            400,
            "ifRev: Expected a nonnegative safe integer",
        )),
    }
}

fn decision_problem(error: board_decisions::Problem) -> BoardError {
    BoardError::new(error.status, error.message)
}

fn malformed(message: impl std::fmt::Display) -> BoardError {
    BoardError::new(400, format!("Import failed: {message}"))
}

fn invalid_board(error: super::Invalid) -> BoardError {
    BoardError::new(if error.capacity() { 409 } else { 400 }, error.to_string())
}

fn encode(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}
