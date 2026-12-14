//! Stored pull request observations, including defaults for earlier Board files.
use super::{
    Checked, Invalid,
    schema::http_url,
    validation::{Field, Rule, TIME, defaulted, empty_list, label, optional, required, units},
};
use crate::js_json::Value;

pub(super) const TRACK: &[Field] = &[
    optional("pr", Rule::Object(PR)),
    optional("branch", label(100)),
    required("heads", Rule::List(&Rule::Object(HEAD), 50)),
    required("reviews", Rule::List(&Rule::Object(REVIEW), 200)),
    required("applied", Rule::List(&Rule::Object(APPLIED), 50)),
];

const SHA: Rule = Rule::Custom(sha);
const DIGEST: Rule = Rule::Custom(digest);
const PR: &[Field] = &[
    required("repository", Rule::Custom(repository)),
    required("number", Rule::Integer(1, (1 << 53) - 1)),
];
const HEAD: &[Field] = &[
    required("sha", SHA),
    optional("base", SHA),
    optional("seal", DIGEST),
    required("at", TIME),
    required("by", label(100)),
    required("gates", Rule::List(&Rule::Object(GATE), 20)),
    defaulted("ci", Rule::List(&Rule::Object(CI), 50), empty_list),
];
const GATE: &[Field] = &[
    required("name", label(80)),
    required("state", Rule::Choice(&["open", "covered", "n/a"])),
    optional("note", label(300)),
    required("at", TIME),
    required("by", label(100)),
];
const CI: &[Field] = &[
    required("name", label(80)),
    required(
        "conclusion",
        Rule::Choice(&["success", "failure", "cancelled", "pending", "skipped"]),
    ),
    optional("url", Rule::Custom(http_url)),
    required("at", TIME),
    required("by", label(100)),
];
const REFERENCE: &[Field] = &[
    required("roomId", label(100)),
    required("messageId", label(100)),
];
const REVIEW: &[Field] = &[
    required("head", SHA),
    required("kind", Rule::Choice(&["source", "text"])),
    required("verdict", Rule::Choice(&["GO", "HOLD"])),
    optional("bodySha256", DIGEST),
    optional("source", Rule::Object(REFERENCE)),
    required("at", TIME),
    required("by", label(100)),
    optional("supersededAt", TIME),
];
const APPLIED: &[Field] = &[
    required("head", SHA),
    required("bodySha256", DIGEST),
    required("approved", Rule::Boolean),
    required("at", TIME),
    required("by", label(100)),
];

fn sha(value: &Value) -> Checked<Value> {
    lowercase_hex(value, 7, "A commit is 7-64 lowercase hex characters")
}

fn digest(value: &Value) -> Checked<Value> {
    lowercase_hex(
        value,
        64,
        "A body digest is 64 lowercase hex characters (sha256)",
    )
}

fn lowercase_hex(value: &Value, min: usize, error: &str) -> Checked<Value> {
    let text = units(value)?;
    if !(min..=64).contains(&text.len())
        || !text.iter().all(|unit| matches!(unit, 48..=57 | 97..=102))
    {
        return Err(Invalid::new(error));
    }
    Ok(value.clone())
}

fn repository(value: &Value) -> Checked<Value> {
    let text = String::from_utf16_lossy(units(value)?);
    if !text
        .split_once('/')
        .is_some_and(|(owner, name)| repository_component(owner) && repository_component(name))
    {
        return Err(Invalid::new("A repository is owner/name"));
    }
    Ok(value.clone())
}

fn repository_component(component: &str) -> bool {
    (1..=100).contains(&component.len())
        && component
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}
