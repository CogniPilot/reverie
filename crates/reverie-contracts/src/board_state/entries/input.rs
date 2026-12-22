use super::{Kind, Result, text};
use crate::{
    board_issues::BoardError,
    board_state::{
        schema::{MARKS, date},
        validation::{Field, Rule, TIME, defaulted, label, object, optional, required, trimmed},
    },
    js_json::{self, Object, Value},
};

pub(super) fn parse(kind: Kind, wire: &str) -> Result<(Object, Option<u64>)> {
    let body = js_json::parse(wire, 64).map_err(|_| BoardError::new(400, "body: Invalid JSON"))?;
    let body = if matches!(body, Value::Null) {
        Value::Object(Object::default())
    } else {
        body
    };
    let Value::Object(mut fields) = object(&body, schema(kind)).map_err(|error| {
        let message = if error.path().is_empty() {
            format!("body{error}")
        } else {
            error.to_string()
        };
        BoardError::new(400, message)
    })?
    else {
        return Err(BoardError::new(400, "body: Expected an object"));
    };
    let revision = match fields.remove_named("ifRev") {
        Some(Value::Number(value)) => Some(value as u64),
        _ => None,
    };
    Ok((fields, revision))
}

fn schema(kind: Kind) -> &'static [Field] {
    match kind {
        Kind::AddMilestone => ADD_MILESTONE,
        Kind::EditMilestone => EDIT_MILESTONE,
        Kind::RecordWin => ADD_WIN,
        Kind::AddBlocker => ADD_BLOCKER,
        Kind::ClearBlocker => CLEAR_BLOCKER,
        Kind::SetMarks => SET_MARKS,
    }
}

const REV: Field = optional("ifRev", TIME);
const ADD_MILESTONE: &[Field] = &[
    required("title", label(200)),
    required("due", Rule::Custom(date)),
    REV,
];
const EDIT_MILESTONE: &[Field] = &[
    optional("title", label(200)),
    optional("due", Rule::Custom(date)),
    REV,
];
const ADD_WIN: &[Field] = &[
    required("text", label(500)),
    optional("who", trimmed(0, 100)),
    REV,
];
const ADD_BLOCKER: &[Field] = &[
    required("who", label(100)),
    required("owner", label(100)),
    required("text", label(500)),
    defaulted("sev", Rule::Choice(&["low", "med", "high"]), medium),
    REV,
];
const CLEAR_BLOCKER: &[Field] = &[REV];
const SET_MARKS: &[Field] = &[required("marks", MARKS), REV];

fn medium() -> Value {
    text("med")
}
