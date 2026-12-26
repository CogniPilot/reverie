//! The console's schemas for hires, hire requests and the whole `experts.json` state.
use super::{
    check::{Checker, same},
    modes::Modes,
    schema::{self, account, effort, label, labels, model, string},
};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::chat_message::trim;

const PHASES: [&str; 6] = [
    "legacy",
    "prepared",
    "issued",
    "launch-returned",
    "recovery-required",
    "not-issued",
];
const HIRE: [&str; 17] = [
    "id",
    "templateId",
    "sessionId",
    "employeeId",
    "owner",
    "by",
    "reason",
    "hiredAt",
    "status",
    "retiredAt",
    "retiredBy",
    "retireReason",
    "budgetStop",
    "requestId",
    "startup",
    "notice",
    "audit",
];
const STATE: [&str; 5] = ["version", "templates", "settings", "hires", "hireRequests"];

fn discriminator(
    checker: &mut Checker,
    from: &Object,
    phases: &[&'static str],
) -> Option<&'static str> {
    let found = match from.get("phase") {
        Some(Value::String(units)) => phases.iter().copied().find(|phase| same(units, phase)),
        _ => None,
    };
    if found.is_none() {
        checker.within("phase", |checker| {
            checker.issue("Invalid discriminator value")
        });
    }
    found
}

/// `ExpertStartupSchema`: the legacy phase alone, or a phase with its session generation.
fn startup(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let phase = discriminator(checker, from, &PHASES)?;
    let mut to = Object::default();
    to.set("phase", string(phase));
    if phase == "legacy" {
        checker.strict(from, &["phase"]);
    } else {
        checker.field(from, &mut to, "sessionGeneration", Checker::generation);
        checker.strict(from, &["phase", "sessionGeneration"]);
    }
    Some(Value::Object(to))
}

fn budget_fields(checker: &mut Checker, from: &Object, to: &mut Object) {
    checker.field(from, to, "planId", |checker, value| {
        checker.trimmed(value, 1, 200)
    });
    checker.field(from, to, "weeklyPercent", |checker, value| {
        let number = checker.number(value)?;
        checker.bounded(number, 1.0, 100.0);
        Some(Value::Number(number))
    });
}

/// `BudgetStopBodySchema`: what a hire asks for.
fn budget_body(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    budget_fields(checker, from, &mut to);
    checker.strict(from, &["planId", "weeklyPercent"]);
    Some(Value::Object(to))
}

/// `BudgetStopSchema`: the stop a hire carries, with what the hourly check recorded.
fn budget_stop(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    const NOTED: [&str; 3] = ["triggeredAt", "uncheckedNoticeAt", "retireFailNoticeAt"];
    let from = checker.object(value)?;
    let mut to = Object::default();
    budget_fields(checker, from, &mut to);
    for key in NOTED {
        checker.optional(from, &mut to, key, Checker::any_number);
    }
    checker.strict(
        from,
        &[
            "planId",
            "weeklyPercent",
            "triggeredAt",
            "uncheckedNoticeAt",
            "retireFailNoticeAt",
        ],
    );
    Some(Value::Object(to))
}

/// `LegacyExpertHireSchema`: the version 1 fields, which version 2 keeps.
fn hire_fields(checker: &mut Checker, from: &Object, to: &mut Object) {
    for key in ["id", "templateId", "sessionId", "employeeId"] {
        checker.field(from, to, key, Checker::any_text);
    }
    checker.optional(from, to, "owner", Checker::any_text);
    checker.field(from, to, "by", Checker::any_text);
    checker.field(from, to, "reason", Checker::any_text);
    checker.field(from, to, "hiredAt", Checker::any_number);
    checker.field(from, to, "status", |checker, value| {
        checker.choice(value, &["active", "retired"])
    });
    checker.optional(from, to, "retiredAt", Checker::any_number);
    checker.optional(from, to, "retiredBy", Checker::any_text);
    checker.optional(from, to, "retireReason", Checker::any_text);
    checker.optional(from, to, "budgetStop", budget_stop);
    checker.optional(from, to, "requestId", Checker::any_text);
}

/// A version 1 hire. Keys it does not name are dropped, as zod drops them.
fn legacy_hire(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    hire_fields(checker, from, &mut to);
    Some(Value::Object(to))
}

/// `ExpertHireSchema`: a hire with its startup journal. Unknown keys are refused.
fn hire(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    hire_fields(checker, from, &mut to);
    checker.field(from, &mut to, "startup", startup);
    checker.optional(from, &mut to, "notice", |checker, value| {
        checker.choice(value, &["unconfirmed", "posted"])
    });
    checker.optional(from, &mut to, "audit", |checker, value| {
        checker.choice(value, &["unconfirmed", "recorded"])
    });
    checker.strict(from, &HIRE);
    if !checker.failed() && !started_as_legacy(&to) {
        let blank =
            |key: &&str| matches!(to.get(key), Some(Value::String(text)) if trim(text).is_empty());
        if let Some(key) = ["id", "employeeId", "sessionId"].into_iter().find(blank) {
            checker.within(key, unidentified);
        }
    }
    Some(Value::Object(to))
}

fn unidentified(checker: &mut Checker) {
    checker.issue("A retained startup requires its exact non-empty identity");
}

fn started_as_legacy(hire: &Object) -> bool {
    matches!(hire.get("startup"), Some(Value::Object(startup)) if schema::holds(startup, "phase", "legacy"))
}

/// `HireRequestFieldsSchema`: the hire a delegate asked for. Unknown keys are dropped.
fn request_fields(checker: &mut Checker, modes: &Modes, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    checker.field(from, &mut to, "workingDir", |checker, value| {
        checker.absolute(value, "workingDir is an absolute path")
    });
    checker.optional(from, &mut to, "mode", |checker, value| {
        checker.mode(value, modes)
    });
    checker.optional(from, &mut to, "model", model);
    checker.optional(from, &mut to, "effort", effort);
    checker.optional(from, &mut to, "accountProfileId", account);
    checker.field(from, &mut to, "reason", |checker, value| {
        checker.trimmed(value, 3, 500)
    });
    checker.optional(from, &mut to, "budgetStop", budget_body);
    checker.optional(from, &mut to, "name", |checker, value| {
        checker.one_line(value, 100, "A name is one line of text")
    });
    checker.optional(from, &mut to, "position", label);
    checker.optional(from, &mut to, "reportsTo", label);
    checker.optional(from, &mut to, "rooms", labels);
    Some(Value::Object(to))
}

/// `HireReservationSchema`: a creation that was issued, or the session it returned.
fn reservation(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let phase = discriminator(checker, from, &["creation-issued", "session-bound"])?;
    let mut to = Object::default();
    to.set("phase", string(phase));
    checker.field(from, &mut to, "at", Checker::any_number);
    if phase == "creation-issued" {
        checker.strict(from, &["phase", "at"]);
        return Some(Value::Object(to));
    }
    checker.field(from, &mut to, "sessionId", |checker, value| {
        let text = checker.text(value)?;
        checker.length(text, 1, usize::MAX);
        if trim(text).is_empty() {
            checker.issue("Invalid input");
        }
        Some(Value::String(text.to_vec()))
    });
    checker.strict(from, &["phase", "at", "sessionId"]);
    Some(Value::Object(to))
}

fn digest(text: &[u16]) -> bool {
    text.len() == 64
        && text
            .iter()
            .all(|unit| matches!(*unit, 0x30..=0x39 | 0x61..=0x66))
}

/// `ExpertHireRequestSchema`. Unknown keys are dropped.
fn request(checker: &mut Checker, modes: &Modes, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    checker.field(from, &mut to, "id", Checker::any_text);
    checker.optional(from, &mut to, "owner", Checker::any_text);
    checker.field(from, &mut to, "templateId", Checker::any_text);
    checker.field(from, &mut to, "templateSha256", |checker, value| {
        checker.pattern(value, usize::MAX, (digest, "Invalid template digest"))
    });
    checker.field(from, &mut to, "fields", |checker, value| {
        request_fields(checker, modes, value)
    });
    checker.field(from, &mut to, "requestedBy", Checker::any_text);
    checker.field(from, &mut to, "requestedAt", Checker::any_number);
    checker.field(from, &mut to, "status", |checker, value| {
        checker.choice(
            value,
            &["pending", "approving", "approved", "declined", "withdrawn"],
        )
    });
    checker.optional(from, &mut to, "decidedAt", Checker::any_number);
    checker.optional(from, &mut to, "decidedBy", Checker::any_text);
    checker.optional(from, &mut to, "note", Checker::any_text);
    checker.optional(from, &mut to, "hireId", Checker::any_text);
    checker.optional(from, &mut to, "reservation", reservation);
    Some(Value::Object(to))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Version {
    /// Read for migration only: its hires have no startup journal.
    One,
    Two,
}

/// `LegacyExpertStateSchema` or `ExpertStateSchema`.
pub(super) fn state(
    checker: &mut Checker,
    modes: &Modes,
    value: Option<&Value>,
    version: Version,
) -> Option<Object> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    let number = if version == Version::One { 1.0 } else { 2.0 };
    checker.field(from, &mut to, "version", |checker, value| {
        if !matches!(value, Some(Value::Number(found)) if *found == number) {
            checker.issue(format!("Invalid input: expected {number}"));
        }
        Some(Value::Number(number))
    });
    checker.field(from, &mut to, "templates", |checker, value| {
        checker.every(value, |checker, value| {
            schema::template(checker, modes, value)
        })
    });
    checker.field(from, &mut to, "settings", schema::settings);
    checker.field(from, &mut to, "hires", |checker, value| {
        let row: fn(&mut Checker, Option<&Value>) -> Option<Value> = if version == Version::One {
            legacy_hire
        } else {
            hire
        };
        checker.every(value, row)
    });
    checker.defaulted(
        (from, &mut to),
        "hireRequests",
        Value::Array(Vec::new()),
        |checker, value| checker.every(value, |checker, value| request(checker, modes, value)),
    );
    if version == Version::Two {
        checker.strict(from, &STATE);
    }
    Some(to)
}
