//! The console's template and settings schemas. A checked value comes back as zod returns it:
//! strings trimmed, defaults filled in and keys in the order of the schema.
use super::{
    check::{Checker, same},
    modes::Modes,
};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::chat_room::normalize_icon;

const ONE_LINE: &str = "Use one line of text";
const TEMPLATE: [&str; 11] = [
    "name",
    "icon",
    "role",
    "persona",
    "expertise",
    "kind",
    "defaults",
    "rooms",
    "id",
    "createdAt",
    "updatedAt",
];
const TEMPLATE_BODY: [&str; 9] = [
    "id",
    "name",
    "icon",
    "role",
    "persona",
    "expertise",
    "kind",
    "defaults",
    "rooms",
];
const SETTINGS: [&str; 8] = [
    "hireDelegates",
    "hireEmployeeDelegates",
    "maxHiresPerDay",
    "maxActive",
    "noticeRoomId",
    "requireBudgetStopForDelegates",
    "delegateWorkingRoot",
    "budgetStopGraceMinutes",
];
pub(super) const EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultracode"];

pub(super) fn string(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

/// `^[a-z0-9][a-z0-9_-]{0,63}$`: an expert id and an account profile id.
pub(super) fn slug(text: &[u16]) -> bool {
    let plain = |unit: &u16| matches!(*unit, 0x30..=0x39 | 0x61..=0x7a);
    (1..=64).contains(&text.len())
        && text.first().is_some_and(plain)
        && text
            .iter()
            .all(|unit| plain(unit) || matches!(*unit, 0x2d | 0x5f))
}

/// `^[a-zA-Z0-9][a-zA-Z0-9._\-[\]/:]*$`.
fn model_id(text: &[u16]) -> bool {
    let plain = |unit: &u16| matches!(*unit, 0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a);
    let mark = |unit: &u16| {
        u8::try_from(*unit)
            .is_ok_and(|byte| matches!(byte, b'.' | b'_' | b'-' | b'[' | b']' | b'/' | b':'))
    };
    text.first().is_some_and(plain) && text.iter().all(|unit| plain(unit) || mark(unit))
}

pub(super) fn model(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    checker.pattern(value, 100, (model_id, "Invalid model id"))
}

pub(super) fn effort(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    checker.choice(value, &EFFORTS)
}

pub(super) fn account(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    checker.pattern(value, usize::MAX, (slug, "Invalid account profile id"))
}

/// `z.string().trim().min(1).max(100)`: a room, session or employee id, or a short label.
pub(super) fn label(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    checker.trimmed(value, 1, 100)
}

/// At most twenty labels.
pub(super) fn labels(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    checker.list(value, 20, label)
}

fn icon(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let text = checker.text(value)?;
    let Some(icon) = normalize_icon(text).filter(|icon| !icon.is_empty()) else {
        checker.issue("An icon is one emoji or at most two characters");
        return None;
    };
    Some(Value::String(icon.to_vec()))
}

fn defaults(checker: &mut Checker, modes: &Modes, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    checker.field(from, &mut to, "mode", |checker, value| {
        checker.mode(value, modes)
    });
    checker.optional(from, &mut to, "model", model);
    checker.optional(from, &mut to, "effort", effort);
    checker.optional(from, &mut to, "accountProfileId", account);
    checker.strict(from, &["mode", "model", "effort", "accountProfileId"]);
    Some(Value::Object(to))
}

/// The fields a template body and a stored template share, in the schema's order.
fn template_fields(checker: &mut Checker, modes: &Modes, from: &Object, to: &mut Object) {
    let line = |most| {
        move |checker: &mut Checker, value: Option<&Value>| checker.one_line(value, most, ONE_LINE)
    };
    checker.field(from, to, "name", line(40));
    checker.field(from, to, "icon", icon);
    checker.field(from, to, "role", line(80));
    checker.field(from, to, "persona", |checker, value| {
        checker.trimmed(value, 1, 4000)
    });
    checker.defaulted(
        (from, &mut *to),
        "expertise",
        Value::Array(Vec::new()),
        |checker, value| checker.list(value, 12, line(60)),
    );
    checker.defaulted(
        (from, &mut *to),
        "kind",
        string("expert"),
        |checker, value| checker.choice(value, &["expert", "implementer"]),
    );
    checker.field(from, to, "defaults", |checker, value| {
        defaults(checker, modes, value)
    });
    checker.defaulted((from, &mut *to), "rooms", Value::Array(Vec::new()), labels);
}

/// `ExpertTemplateBodySchema`: what the owner sends for a template.
pub(super) fn template_body(
    checker: &mut Checker,
    modes: &Modes,
    value: Option<&Value>,
) -> Option<Object> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    checker.optional(from, &mut to, "id", Checker::any_text);
    template_fields(checker, modes, from, &mut to);
    checker.strict(from, &TEMPLATE_BODY);
    Some(to)
}

/// `ExpertTemplateSchema`: a stored template.
pub(super) fn template(
    checker: &mut Checker,
    modes: &Modes,
    value: Option<&Value>,
) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    template_fields(checker, modes, from, &mut to);
    checker.field(from, &mut to, "id", |checker, value| {
        checker.pattern(value, usize::MAX, (slug, "Invalid expert id"))
    });
    checker.field(from, &mut to, "createdAt", Checker::any_number);
    checker.field(from, &mut to, "updatedAt", Checker::any_number);
    checker.strict(from, &TEMPLATE);
    Some(Value::Object(to))
}

fn listed(settings: &Object, key: &str) -> usize {
    match settings.get(key) {
        Some(Value::Array(items)) => items.len(),
        _ => 0,
    }
}

/// `ExpertSettingsSchema`.
pub(super) fn settings(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    let none = || Value::Array(Vec::new());
    checker.defaulted((from, &mut to), "hireDelegates", none(), labels);
    checker.defaulted((from, &mut to), "hireEmployeeDelegates", none(), labels);
    checker.defaulted(
        (from, &mut to),
        "maxHiresPerDay",
        Value::Number(2.0),
        |checker, value| checker.count(value, 0, 20),
    );
    checker.defaulted(
        (from, &mut to),
        "maxActive",
        Value::Number(5.0),
        |checker, value| checker.count(value, 0, 50),
    );
    checker.optional(from, &mut to, "noticeRoomId", label);
    checker.defaulted(
        (from, &mut to),
        "requireBudgetStopForDelegates",
        Value::Bool(false),
        Checker::boolean,
    );
    checker.optional(from, &mut to, "delegateWorkingRoot", |checker, value| {
        checker.absolute(value, "delegateWorkingRoot is an absolute path")
    });
    checker.defaulted(
        (from, &mut to),
        "budgetStopGraceMinutes",
        Value::Number(10.0),
        |checker, value| checker.count(value, 1, 120),
    );
    checker.strict(from, &SETTINGS);
    if !checker.failed() && listed(&to, "hireDelegates") + listed(&to, "hireEmployeeDelegates") > 20
    {
        checker.issue(
            "Choose at most 20 hiring delegates across employee and legacy session permissions",
        );
    }
    Some(Value::Object(to))
}

/// Whether a row's field holds exactly `text`.
pub(super) fn holds(row: &Object, key: &str, text: &str) -> bool {
    matches!(row.get(key), Some(Value::String(units)) if same(units, text))
}
