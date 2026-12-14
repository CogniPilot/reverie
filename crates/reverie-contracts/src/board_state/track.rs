//! Stored pull request observations, including defaults for earlier Board files.
mod command;
mod record;
#[cfg(test)]
mod tests;
mod view;

pub use command::Command;
use record::{Record, Stamp, encode, parse_object, text};
pub use view::View;

use super::{
    Checked, Invalid,
    schema::http_url,
    validation::{Field, Rule, TIME, defaulted, empty_list, label, optional, required, units},
};
use crate::js_json::Value;

const MAX_HEADS: usize = 50;
const MAX_REVIEWS: usize = 200;
const MAX_APPLIED: usize = 50;
const MAX_GATES: usize = 20;
const MAX_CI: usize = 50;

pub(super) const TRACK: &[Field] = &[
    optional("pr", Rule::Object(PR)),
    optional("branch", label(100)),
    required("heads", Rule::List(&Rule::Object(HEAD), MAX_HEADS)),
    required("reviews", Rule::List(&Rule::Object(REVIEW), MAX_REVIEWS)),
    required("applied", Rule::List(&Rule::Object(APPLIED), MAX_APPLIED)),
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
    required("gates", Rule::List(&Rule::Object(GATE), MAX_GATES)),
    defaulted("ci", Rule::List(&Rule::Object(CI), MAX_CI), empty_list),
];
const GATE_NAME: Field = required("name", label(80));
pub const GATE_STATES: &[&str] = &["open", "covered", "n/a"];
pub const CI_CONCLUSIONS: &[&str] = &["success", "failure", "cancelled", "pending", "skipped"];
pub const REVIEW_KINDS: &[&str] = &["source", "text"];
pub const REVIEW_VERDICTS: &[&str] = &["GO", "HOLD"];
const GATE_STATE: Field = required("state", Rule::Choice(GATE_STATES));
const GATE_NOTE: Field = optional("note", label(300));
const GATE: &[Field] = &[
    GATE_NAME,
    GATE_STATE,
    GATE_NOTE,
    required("at", TIME),
    required("by", label(100)),
];
const CI_CONCLUSION: Field = required("conclusion", Rule::Choice(CI_CONCLUSIONS));
const CI: &[Field] = &[
    GATE_NAME,
    CI_CONCLUSION,
    optional("url", Rule::Custom(http_url)),
    required("at", TIME),
    required("by", label(100)),
];
const REFERENCE: &[Field] = &[
    required("roomId", label(100)),
    required("messageId", label(100)),
];
const HEAD_REF: Field = required("head", SHA);
const REVIEW_KIND: Field = required("kind", Rule::Choice(REVIEW_KINDS));
const VERDICT: Field = required("verdict", Rule::Choice(REVIEW_VERDICTS));
const SOURCE: Field = optional("source", Rule::Object(REFERENCE));
const REVIEW: &[Field] = &[
    HEAD_REF,
    REVIEW_KIND,
    VERDICT,
    optional("bodySha256", DIGEST),
    SOURCE,
    required("at", TIME),
    required("by", label(100)),
    optional("supersededAt", TIME),
];
const APPLIED: &[Field] = &[
    HEAD_REF,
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
