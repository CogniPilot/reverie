use super::{BoardError, Kind, Object, Result, Value, fields, js_json, key_is};
use crate::board_state::{
    schema::ISSUE,
    validation::{TIME, proto_key},
};

const EDITABLE: &[&str] = &[
    "title",
    "description",
    "acceptance",
    "owner",
    "status",
    "reason",
    "tags",
    "milestoneId",
    "start",
    "end",
    "scale",
    "source",
    "links",
];

pub(super) fn parse(kind: Kind, wire: &str) -> Result<Object> {
    let value =
        js_json::parse(wire, 16).map_err(|_| BoardError::new(400, "body: Invalid issue fields"))?;
    let empty = Object::default();
    let source = if value == Value::Null {
        &empty
    } else {
        fields(&value).map_err(|error| BoardError::new(400, format!("body{error}")))?
    };
    let mut result = Object::default();
    for name in EDITABLE.iter().copied().filter(|field| allows(kind, field)) {
        if let Some(value) = check_field(kind, source, name)? {
            result.set(name, value);
        }
    }
    if let Some(rev) = source.get("ifRev") {
        result.set(
            "ifRev",
            TIME.check(rev)
                .map_err(|_| BoardError::new(400, "ifRev: Expected a nonnegative safe integer"))?,
        );
    }
    if let Some((key, _)) = source.entries().iter().find(|(key, _)| unknown(kind, key)) {
        return Err(BoardError::new(
            400,
            format!("body: Unrecognized key {:?}", String::from_utf16_lossy(key)),
        ));
    }
    if kind == Kind::Edit && result.len() == usize::from(result.get("ifRev").is_some()) {
        return Err(BoardError::new(400, "Nothing to change"));
    }
    Ok(result)
}

fn check_field(kind: Kind, source: &Object, name: &str) -> Result<Option<Value>> {
    let field = ISSUE
        .iter()
        .find(|field| field.name() == name)
        .ok_or_else(BoardError::unavailable)?;
    match source.get(name) {
        Some(Value::Null) if kind == Kind::Edit && name == "owner" => Ok(Some(Value::Null)),
        Some(value) => field
            .check(value)
            .map(Some)
            .map_err(|error| BoardError::new(400, error.to_string())),
        None if kind == Kind::Create && matches!(name, "title" | "tags" | "scale") => field
            .read(source)
            .map_err(|error| BoardError::new(400, format!("{name}{error}"))),
        None => Ok(None),
    }
}

fn allows(kind: Kind, field: &str) -> bool {
    kind == Kind::Create || field != "source"
}

fn unknown(kind: Kind, key: &[u16]) -> bool {
    !proto_key(key)
        && !key_is(key, "ifRev")
        && !EDITABLE
            .iter()
            .any(|name| key_is(key, name) && allows(kind, name))
}
