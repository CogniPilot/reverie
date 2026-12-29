//! Exact company effects of a reserved Docker plan move.
mod completion;
mod recovery;

pub use completion::{Handoff, HandoffSubmission, IssuedHandoff, TargetCompletion};
pub use recovery::lock_provider_recovery;
pub(crate) use recovery::{HeldTargetScope, held_target_scope};

use super::{
    actor::dispatch_issued,
    docker::validate_cursor,
    status::{encode, is_text, object},
};
use crate::main_state::{MainStatePublication, PublicationKind, Submission};
use reverie_contracts::{
    docker_worker_source::runtime_recipe_digest,
    js_json::{self, Object, Value},
    native_thread::Profile,
    plan_move_status::valid_seed_scope,
    plan_move_transition::{company_target_projection, require_company_target},
};
use reverie_core::plan_move::MAX_JOURNAL_BYTES;

const INVALID: &str = "Original target is unavailable";
const SOURCE_CHANGED: &str = "The original company source changed";
const PUBLICATION_CHANGED: &str = "The original company publication changed";
const READY_CHANGED: &str = "The target ready publication changed";
const RECIPE_CHANGED: &str = "The selected publication recipe changed";
const SAVED_CHANGED: &str = "The target saved session already differs";
type Result<T> = std::result::Result<T, &'static str>;

/// A projection of the original journal. The current requester and Engine
/// must still be checked at publication.
pub struct PlanCompanyPublication {
    source: Value,
    source_binding: Value,
    target: Value,
    target_binding: Value,
    template: String,
    marker: Marker,
    return_to_office: bool,
}

pub struct CompanyPatch {
    pub employee: Option<(usize, Object)>,
    pub continuation: (usize, Value),
}

impl CompanyPatch {
    pub fn wire(self) -> String {
        let mut patch = Object::default();
        if let Some((index, employee)) = self.employee {
            patch.set("employeeIndex", Value::Number(index as f64));
            patch.set("employee", Value::Object(employee));
        }
        let (index, continuation) = self.continuation;
        patch.set("continuationIndex", Value::Number(index as f64));
        patch.set("continuation", continuation);
        encode(&Value::Object(patch))
    }
}

#[derive(PartialEq, Eq)]
enum Marker {
    Absent,
    Issued,
    Published,
}

impl PlanCompanyPublication {
    pub fn open(wire: &str) -> Result<Self> {
        let cursor = decode(wire, MAX_JOURNAL_BYTES as usize)?;
        Self::from_cursor(object(Some(&cursor)).ok_or(INVALID)?)
    }

    fn from_cursor(cursor: &Object) -> Result<Self> {
        validate_cursor(cursor).map_err(|_| INVALID)?;
        if !dispatch_issued(cursor).map_err(|_| INVALID)? {
            return Err(INVALID);
        }
        let seed = value(cursor, "seed")?;
        if !valid_seed_scope(&encode(seed)) {
            return Err(INVALID);
        }
        let seed = object(Some(seed)).ok_or(INVALID)?;
        let source = child(seed, "source")?;
        let target = child(seed, "target")?;
        let work = child(cursor, "work")?;
        let source_binding = child(source, "binding")?;
        let source_record = child(source, "record")?;
        require_company_target(source_record, source_binding, target, work)?;
        let (binding, digest) =
            company_target_projection(work, value(target, "templateDigest")?).ok_or(INVALID)?;
        let work = Value::Object(work.clone());
        let template = super::status::text(target, "templateDigest", 64, 64)
            .ok()
            .and_then(|units| String::from_utf16(units).ok())
            .ok_or(INVALID)?;
        let marker = marker(cursor, &digest)?;
        Ok(Self {
            source: Value::Object(source_record.clone()),
            source_binding: Value::Object(source_binding.clone()),
            target: work,
            target_binding: binding,
            template,
            marker,
            return_to_office: seed.get("returnToOffice") == Some(&Value::Bool(true)),
        })
    }

    pub fn require_source(&self, company: &str) -> Result<()> {
        let company = Company::read(company)?;
        self.original(&company)?;
        Ok(())
    }

    pub fn require_session(&self, saved: &str) -> Result<()> {
        let saved = decode(saved, MAX_JOURNAL_BYTES as usize)?;
        self.saved_session_id(&saved).map(|_| ())
    }

    /// Bind this journal's target to the checked write before exposing the
    /// projected bytes. The caller still fences the journal at the rename.
    pub fn submit_session(
        &self,
        writer: &mut MainStatePublication,
        state: &str,
        saved: &str,
    ) -> Result<(Submission, String)> {
        let attempted = self.project_session(state, saved)?;
        let ticket = writer
            .submit(attempted.clone(), PublicationKind::Checked)
            .map_err(|_| PUBLICATION_CHANGED)?;
        Ok((ticket, attempted))
    }

    fn project_session(&self, state: &str, saved: &str) -> Result<String> {
        if self.marker == Marker::Absent {
            return Err(PUBLICATION_CHANGED);
        }
        let saved = decode(saved, MAX_JOURNAL_BYTES as usize)?;
        let session = self.saved_session_id(&saved)?;
        // The main-state writer has already loaded this snapshot and can
        // preserve installed files larger than its default disk-read bound.
        let mut projected = js_json::parse_unique(state, 128).map_err(|_| INVALID)?;
        let Value::Object(root) = &mut projected else {
            return Err(PUBLICATION_CHANGED);
        };
        let Some(Value::Object(sessions)) = root.get_mut("sessions") else {
            return Err(PUBLICATION_CHANGED);
        };
        if let Some(existing) = sessions.get_units(session) {
            return equivalent(existing, &saved)
                .then(|| state.to_owned())
                .ok_or(SAVED_CHANGED);
        }
        sessions.insert(session.to_vec(), saved);
        Ok(encode(&projected))
    }

    fn saved_session_id<'a>(&self, saved: &'a Value) -> Result<&'a [u16]> {
        let saved = object(Some(saved)).ok_or(PUBLICATION_CHANGED)?;
        let work = object(Some(&self.target)).ok_or(INVALID)?;
        let request = child(work, "request")?;
        let account = child(child(work, "planReplacement")?, "account")?;
        let matching_profile = object(saved.get("subscriptionProfile")).is_some_and(|profile| {
            profile.get("id") == account.get("id")
                && profile.get("provider") == account.get("provider")
        });
        if saved.get("id") != request.get("sessionId")
            || saved.get("owner") != work.get("owner")
            || (saved.get("subscriptionProfile").is_some() && !matching_profile)
        {
            return Err(SAVED_CHANGED);
        }
        match saved.get("id") {
            Some(Value::String(id)) => Ok(id),
            _ => Err(SAVED_CHANGED),
        }
    }

    pub fn require_recipe(&self, recipe: &str, profile: Option<Profile>) -> Result<()> {
        if runtime_recipe_digest(recipe, profile).map_err(|_| RECIPE_CHANGED)? != self.template {
            return Err(RECIPE_CHANGED);
        }
        Ok(())
    }

    pub fn publish(
        &self,
        company: &str,
        recipe: &str,
        profile: Option<Profile>,
    ) -> Result<CompanyPatch> {
        if self.marker != Marker::Issued || !self.work_phase("provider-issued") {
            return Err(PUBLICATION_CHANGED);
        }
        self.require_recipe(recipe, profile)?;
        let recipe = decode(recipe, MAX_JOURNAL_BYTES as usize).map_err(|_| RECIPE_CHANGED)?;
        let company = Company::read(company)?;
        let original = self.original(&company)?;
        let target = object(Some(&self.target_binding)).ok_or(INVALID)?;
        let work = object(Some(&self.target)).ok_or(INVALID)?;
        let mut employee = original.employee.clone();
        employee.set("sessionId", value(target, "sessionId")?.clone());
        employee.set(
            "sessionGeneration",
            value(target, "sessionGeneration")?.clone(),
        );
        employee.set("runtimeRecipe", recipe);
        employee.set("dockerBinding", self.target_binding.clone());
        employee.set("dockerResourcePolicy", value(work, "policy")?.clone());
        if self.return_to_office {
            employee.set("onVacation", Value::Bool(false));
            employee.set("desiredRunning", Value::Bool(true));
            employee.set("wakeAttempts", Value::Array(Vec::new()));
        }
        Ok(original.patch(Some(employee), self.target.clone()))
    }

    fn needs_ready(&self, actual: &str) -> Result<bool> {
        let actual = decode(actual, MAX_JOURNAL_BYTES as usize)?;
        Ok(self.work_phase("ready") && matches_phase(&self.target, &actual, "provider-issued"))
    }

    pub fn ready(&self, company: &str) -> Result<CompanyPatch> {
        if self.marker == Marker::Absent || !self.work_phase("ready") {
            return Err(READY_CHANGED);
        }
        let company = Company::read(company)?;
        let work = object(Some(&self.target)).ok_or(INVALID)?;
        let selected = company
            .select(value(work, "employeeId")?)
            .map_err(|_| READY_CHANGED)?;
        let binding = object(Some(&self.target_binding)).ok_or(INVALID)?;
        if !continuation_current(selected.continuation, &self.target)
            || !equivalent(
                &self.target_binding,
                value(selected.employee, "dockerBinding")?,
            )
            || selected.employee.get("owner") != work.get("owner")
            || selected.employee.get("sessionId") != binding.get("sessionId")
            || selected.employee.get("sessionGeneration") != binding.get("sessionGeneration")
        {
            return Err(READY_CHANGED);
        }
        Ok(selected.patch(None, self.target.clone()))
    }

    fn work_phase(&self, phase: &str) -> bool {
        object(Some(&self.target)).is_some_and(|work| is_text(work, "phase", phase))
    }

    fn require_held_claude(&self, company: &str, saved: &str) -> Result<()> {
        if !self.work_phase("provider-issued") {
            return Err(READY_CHANGED);
        }
        let work = object(Some(&self.target)).ok_or(INVALID)?;
        let account = child(child(work, "planReplacement")?, "account")?;
        if work.get("owner").is_some() || !is_text(account, "provider", "anthropic") {
            return Err(READY_CHANGED);
        }
        self.require_session(saved)?;
        let company = Company::read(company)?;
        let selected = company.select(value(work, "employeeId")?)?;
        let binding = object(Some(&self.target_binding)).ok_or(INVALID)?;
        let employee = selected.employee;
        // The continuation observer can record that the exact laptop runs
        // before the move proves its composer. The move's own work phase
        // above remains the readiness boundary for provider recovery.
        if !continuation_current(&self.target, selected.continuation)
            || !equivalent(&self.target_binding, value(employee, "dockerBinding")?)
            || employee.get("owner").is_some()
            || employee.get("sessionId") != binding.get("sessionId")
            || employee.get("sessionGeneration") != binding.get("sessionGeneration")
            || employee.get("desiredRunning") != Some(&Value::Bool(true))
            || employee.get("onVacation") == Some(&Value::Bool(true))
            || employee.get("bindingMigration").is_some()
        {
            return Err(READY_CHANGED);
        }
        self.require_recipe(
            &encode(value(employee, "runtimeRecipe")?),
            Some(Profile::ConversationChain),
        )
    }

    fn original<'a>(&self, company: &'a Company) -> Result<Selected<'a>> {
        let source = object(Some(&self.source)).ok_or(INVALID)?;
        let binding = object(Some(&self.source_binding)).ok_or(INVALID)?;
        let target = object(Some(&self.target_binding)).ok_or(INVALID)?;
        let selected = company.select(value(source, "employeeId")?)?;
        let employee = selected.employee;
        if employee.get("owner") != source.get("owner")
            || !equivalent(&self.source_binding, value(employee, "dockerBinding")?)
            || employee.get("sessionId") != binding.get("sessionId")
            || employee.get("sessionGeneration") != binding.get("sessionGeneration")
            || (self.return_to_office
                && !(employee.get("onVacation") == Some(&Value::Bool(true))
                    && employee.get("desiredRunning") == Some(&Value::Bool(false))))
            || !continuation_current(&self.source, selected.continuation)
            || company
                .employees
                .iter()
                .filter_map(|employee| object(Some(employee)))
                .any(|employee| employee.get("sessionId") == target.get("sessionId"))
        {
            return Err(SOURCE_CHANGED);
        }
        Ok(selected)
    }
}

fn marker(cursor: &Object, digest: &str) -> Result<Marker> {
    let Some(marker) = cursor.get("companyPublication") else {
        return Ok(Marker::Absent);
    };
    let marker = object(Some(marker)).ok_or(PUBLICATION_CHANGED)?;
    if !is_text(marker, "digest", digest) {
        return Err(PUBLICATION_CHANGED);
    }
    if is_text(marker, "phase", "issued") {
        Ok(Marker::Issued)
    } else if is_text(marker, "phase", "published") {
        Ok(Marker::Published)
    } else {
        Err(PUBLICATION_CHANGED)
    }
}

struct Company {
    employees: Vec<Value>,
    continuations: Vec<Value>,
}

struct Selected<'a> {
    employee_index: usize,
    continuation_index: usize,
    employee: &'a Object,
    continuation: &'a Value,
}

impl Company {
    fn read(wire: &str) -> Result<Self> {
        let Value::Object(mut company) = decode(wire, crate::main_state::MAX_BYTES)? else {
            return Err(SOURCE_CHANGED);
        };
        Ok(Self {
            employees: sequence(&mut company, "employees")?,
            continuations: sequence(&mut company, "dockerEmployeeContinuations")?,
        })
    }

    fn select(&self, id: &Value) -> Result<Selected<'_>> {
        let (employee_index, employee) = select(&self.employees, "id", id)?;
        let (continuation_index, continuation) = select(&self.continuations, "employeeId", id)?;
        let employee = object(Some(employee)).ok_or(SOURCE_CHANGED)?;
        Ok(Selected {
            employee_index,
            continuation_index,
            employee,
            continuation,
        })
    }
}

impl Selected<'_> {
    fn patch(&self, employee: Option<Object>, continuation: Value) -> CompanyPatch {
        CompanyPatch {
            employee: employee.map(|employee| (self.employee_index, employee)),
            continuation: (self.continuation_index, continuation),
        }
    }
}

fn select<'a>(rows: &'a [Value], key: &str, id: &Value) -> Result<(usize, &'a Value)> {
    let mut matching = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| object(Some(row)).and_then(|row| row.get(key)) == Some(id));
    let one = matching.next().ok_or(SOURCE_CHANGED)?;
    if matching.next().is_some() {
        return Err(SOURCE_CHANGED);
    }
    Ok(one)
}

fn sequence(parent: &mut Object, key: &str) -> Result<Vec<Value>> {
    match parent.remove_named(key) {
        Some(Value::Array(rows)) => Ok(rows),
        _ => Err(SOURCE_CHANGED),
    }
}

fn continuation_current(before: &Value, actual: &Value) -> bool {
    equivalent(before, actual)
        || (object(Some(before)).is_some_and(|before| is_text(before, "phase", "provider-issued"))
            && matches_phase(before, actual, "ready"))
}

/// The only tolerated drift is the original provider's acknowledgement of readiness.
pub fn source_current_wire(before: &str, actual: &str) -> bool {
    let before = decode(before, MAX_JOURNAL_BYTES as usize);
    let actual = decode(actual, MAX_JOURNAL_BYTES as usize);
    matches!((before, actual), (Ok(before), Ok(actual)) if continuation_current(&before, &actual))
}

fn matches_phase(expected: &Value, actual: &Value, phase: &str) -> bool {
    if !object(Some(actual)).is_some_and(|actual| is_text(actual, "phase", phase)) {
        return false;
    }
    let Some(expected) = object(Some(expected)) else {
        return false;
    };
    let mut expected = expected.clone();
    expected.set("phase", string(phase));
    equivalent(&Value::Object(expected), actual)
}

fn equivalent(left: &Value, right: &Value) -> bool {
    if left == right {
        return true;
    }
    let mut left_wire = String::new();
    let mut right_wire = String::new();
    js_json::stringify_sorted(left, &mut left_wire);
    js_json::stringify_sorted(right, &mut right_wire);
    left_wire == right_wire
}

fn decode(wire: &str, bound: usize) -> Result<Value> {
    if wire.len() > bound {
        return Err(INVALID);
    }
    js_json::parse_unique(wire, 128).map_err(|_| INVALID)
}

fn child<'a>(parent: &'a Object, key: &str) -> Result<&'a Object> {
    object(parent.get(key)).ok_or(INVALID)
}

fn value<'a>(parent: &'a Object, key: &str) -> Result<&'a Value> {
    parent.get(key).ok_or(INVALID)
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

#[cfg(test)]
mod tests;
