use super::{
    Checked, Invalid,
    track::TRACK,
    validation::{
        Field, Rule, TIME, defaulted, empty_list, empty_map, empty_string, fields, label, optional,
        original, proto_key, required, trimmed, units,
    },
};
use crate::{
    board_decisions,
    board_issues::{ISSUE_STATUSES, ISSUE_TITLE_MAX, valid_id},
    js_json::Value,
};
use reverie_core::chat_message::trim;

pub(super) const BOARD: &[Field] = &[
    required("version", Rule::Integer(1, 1)),
    required("rev", TIME),
    required("issues", Rule::List(&Rule::Object(ISSUE), 4_000)),
    required("milestones", Rule::List(&Rule::Object(MILESTONE), 200)),
    required("wins", Rule::List(&Rule::Object(WIN), 500)),
    required("blockers", Rule::List(&Rule::Object(BLOCKER), 500)),
    required("decisions", Rule::List(&Rule::Custom(decision), 500)),
    required("agents", Rule::Record(&Rule::Object(AGENT_NOTE))),
    required("marks", MARKS),
    required("plans", Rule::Record(&Rule::Object(PLAN_NOTE))),
    defaulted(
        "pollNotes",
        Rule::Record(&Rule::Custom(poll_note)),
        empty_map,
    ),
];

const ID: Rule = Rule::Custom(id);
const LINK: &[Field] = &[
    required("url", Rule::Custom(http_url)),
    defaulted(
        "kind",
        Rule::Choice(&["github-issue", "github-pr", "report", "other"]),
        other,
    ),
];
const ISSUE_SOURCE: &[Field] = &[
    required("roomId", original(1, 100)),
    required("messageId", original(1, 100)),
];
pub(super) const ISSUE: &[Field] = &[
    required("id", ID),
    required("title", label(ISSUE_TITLE_MAX)),
    optional("description", trimmed(0, 8_000)),
    optional("acceptance", Rule::List(&label(500), 24)),
    optional("owner", original(0, 100)),
    optional("ownerLabel", original(0, 100)),
    optional("requester", original(0, 100)),
    optional("source", Rule::Object(ISSUE_SOURCE)),
    required("status", Rule::Choice(&ISSUE_STATUSES)),
    optional("reason", trimmed(0, 500)),
    defaulted("tags", Rule::List(&label(40), 20), empty_list),
    optional("milestoneId", ID),
    defaulted("links", Rule::List(&Rule::Object(LINK), 20), empty_list),
    optional("start", TIME),
    optional("end", TIME),
    defaulted("scale", Rule::Choice(&["hour", "day"]), day),
    required("createdAt", TIME),
    required("updatedAt", TIME),
    optional("doneAt", TIME),
    optional("track", Rule::Object(TRACK)),
];

const MILESTONE: &[Field] = &[
    required("id", ID),
    required("title", label(200)),
    required("due", Rule::Custom(date)),
    required("createdAt", TIME),
    required("updatedAt", TIME),
];
const WIN: &[Field] = &[
    required("id", ID),
    required("at", TIME),
    required("who", label(100)),
    required("text", label(500)),
];
const BLOCKER: &[Field] = &[
    required("id", ID),
    required("since", TIME),
    required("who", label(100)),
    required("owner", label(100)),
    required("sev", Rule::Choice(&["low", "med", "high"])),
    required("text", label(500)),
    optional("clearedAt", TIME),
    optional("clearedBy", original(0, 100)),
];
pub(super) const FOCUS: Rule = trimmed(0, 500);
pub(super) const RECEIPTS: Rule = Rule::List(&label(300), 20);
const AGENT_NOTE: &[Field] = &[
    defaulted("focus", FOCUS, empty_string),
    defaulted("receipts", RECEIPTS, empty_list),
    required("updatedAt", TIME),
    required("updatedBy", original(0, 100)),
];
pub(super) const MARKS: Rule = Rule::List(&Rule::Object(MARK), 100);
const MARK: &[Field] = &[required("t", TIME), required("label", label(100))];
const PLAN_NOTE: &[Field] = &[
    defaulted("name", original(0, 100), empty_string),
    defaulted("who", original(0, 300), empty_string),
];
const POLL_NOTE: &[Field] = &[
    // The note field definitions are shared with decision commands.
    required("updatedAt", TIME),
    required("updatedBy", original(0, 100)),
];

fn id(value: &Value) -> Checked<Value> {
    let id = String::from_utf16_lossy(units(value)?);
    if !valid_id(&id) {
        return Err(Invalid::new("An id is 1-64 letters, digits or _ . : -"));
    }
    Ok(value.clone())
}

fn text_value(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

fn day() -> Value {
    text_value("day")
}

fn other() -> Value {
    text_value("other")
}

pub(super) fn date(value: &Value) -> Checked<Value> {
    let text = units(value)?;
    if text.len() != 10
        || !text.iter().enumerate().all(|(index, unit)| {
            if matches!(index, 4 | 7) {
                *unit == u16::from(b'-')
            } else {
                (48..=57).contains(unit)
            }
        })
    {
        return Err(Invalid::new("due is YYYY-MM-DD"));
    }
    Ok(value.clone())
}

pub(super) fn http_url(value: &Value) -> Checked<Value> {
    let text = trim(units(value)?);
    if text.len() > 2_000 {
        return Err(Invalid::limit("Expected at most 2000 characters"));
    }
    let url = String::from_utf16_lossy(text);
    let prefix = url.split_once("://").map(|(scheme, _)| scheme);
    if !prefix.is_some_and(|scheme| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) || url::Url::parse(&url).is_err()
    {
        return Err(Invalid::new("A link is an http(s) URL"));
    }
    Ok(Value::String(text.to_vec()))
}

fn decision(value: &Value) -> Checked<Value> {
    board_decisions::schema::canonical(fields(value)?)
        .map(Value::Object)
        .map_err(|error| Invalid::new(error.message))
}

fn poll_note(value: &Value) -> Checked<Value> {
    let source = fields(value)?;
    let mut note = board_decisions::schema::note(source, false)
        .map_err(|error| Invalid::new(error.message))?;
    let mut stamp = crate::js_json::Object::default();
    for (key, value) in source.entries() {
        if proto_key(key)
            || ["summary", "recommendation", "tradeoff"]
                .iter()
                .any(|field| key.iter().copied().eq(field.encode_utf16()))
        {
            continue;
        }
        stamp.insert(key.clone(), value.clone());
    }
    let stamp = Rule::Object(POLL_NOTE).check(&Value::Object(stamp))?;
    for (key, value) in fields(&stamp)?.entries() {
        note.insert(key.clone(), value.clone());
    }
    Ok(Value::Object(note))
}
