//! Submit decision commands to the same Board API used by the browser.
mod input;

use super::{
    array, field, object,
    write::{Client, Output, board_data, exact_card, message, refusal, revision},
};
use crate::{OfficeRequest, ReadError, RequestMethod, encode_component};
use clap::Subcommand;
use input::{Add, Choose, Target, Update};
use reverie_contracts::{board_decisions::Command, board_issues::valid_id, js_json::Value};

const DECISIONS: &str = "/api/board/decisions";
const UNCONFIRMED: &str =
    "The Office did not confirm this decision. Read the current card before retrying.";
type Result<T> = std::result::Result<T, String>;
type SendResult = std::result::Result<String, ReadError>;

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Read one decision and its current choice key, if you are the owner.
    Show { id: String },
    /// Add a question with two or more selectable choices.
    Add(Box<Add>),
    /// Update an existing decision's notes or choices.
    Update(Box<Update>),
    /// Dismiss the exact decision without selecting an option.
    Clear(Target),
    /// Select an option as the owner using the key from decision show.
    Choose(Choose),
}

pub(crate) fn run(
    action: &Action,
    base: &str,
    headers: Vec<(&'static str, String)>,
    worker: bool,
    send: impl FnMut(OfficeRequest<'_>) -> SendResult,
) -> Result<Output> {
    let mut client = Client::new(base, headers, worker, send);
    if let Action::Show { id } = action {
        let reply = client
            .request(RequestMethod::Get, &path(Some(id), "")?, None)
            .map_err(refusal)?;
        return show(&reply, id);
    }
    let change = action.change()?;
    let requested = change.command.requested_id();
    let path = path(change.target, change.suffix)?;
    client.add_browser_origin().map_err(message)?;
    let reply = client
        .request(change.method, &path, Some(&change.command.fields()))
        .map_err(refusal)?;
    confirmed(
        &reply,
        change.target.or(requested.as_deref()),
        &change.command,
        action,
    )
}

fn path(id: Option<&str>, suffix: &str) -> Result<String> {
    let mut path = DECISIONS.to_owned();
    if let Some(id) = id {
        if !valid_id(id) {
            return Err("Use an exact decision ID (1–64 letters, digits or _ . : -).".into());
        }
        path.push('/');
        encode_component(&mut path, id);
        path.push_str(suffix);
    }
    Ok(path)
}

fn confirmed(
    raw: &str,
    expected: Option<&str>,
    command: &Command,
    action: &Action,
) -> Result<Output> {
    let (data, parsed) = board_data(raw).map_err(message)?;
    let item = exact_card(&parsed, expected).map_err(|_| UNCONFIRMED)?;
    let id = field(item, "id").ok_or(UNCONFIRMED)?;
    let rev = revision(&parsed).map_err(|_| UNCONFIRMED)?;
    let closed = matches!(item.get("clearedAt"), Some(Value::Number(at)) if *at > 0.0);
    let expected_choice = command.chosen_option();
    if command
        .expected_revision()
        .is_some_and(|expected| rev != expected + 1)
        || (matches!(action, Action::Choose(_) | Action::Clear(_)) && !closed)
        || (expected_choice.is_some() && field(item, "chosen") != expected_choice)
    {
        return Err(UNCONFIRMED.into());
    }
    let suffix = match action {
        Action::Add(_) => "",
        Action::Update(_) => " updated",
        Action::Clear(_) => " cleared",
        Action::Choose(_) => " answered",
        Action::Show { .. } => return Err(UNCONFIRMED.into()),
    };
    Ok(Output {
        data,
        text: format!("decision {id}{suffix} (rev {rev})"),
        warning: None,
    })
}

fn show(raw: &str, id: &str) -> Result<Output> {
    let (data, parsed) = board_data(raw).map_err(message)?;
    let item = exact_card(&parsed, Some(id)).map_err(|_| UNCONFIRMED)?;
    let question = field(item, "text").ok_or(UNCONFIRMED)?;
    let rev = revision(&parsed).map_err(|_| UNCONFIRMED)?;
    let mut lines = vec![
        format!("decision {id} (rev {rev})"),
        format!("{question:?}"),
    ];
    for (label, key) in [
        ("Where", "where"),
        ("Summary", "summary"),
        ("Tradeoff", "tradeoff"),
    ] {
        if let Some(value) = field(item, key) {
            lines.push(format!("{label}: {value:?}"));
        }
    }
    for choice in array(item, "options").into_iter().flatten() {
        let Value::String(choice) = choice else {
            return Err(UNCONFIRMED.into());
        };
        lines.push(format!("  {:?}", String::from_utf16_lossy(choice)));
    }
    if let Some(recommendation) = item.get("recommendation").and_then(object) {
        let option = field(recommendation, "option").ok_or(UNCONFIRMED)?;
        lines.push(format!("Recommended: {option:?}"));
        if let Some(reason) = field(recommendation, "reason").filter(|reason| !reason.is_empty()) {
            lines.push(format!("Reason: {reason:?}"));
        }
    }
    if let Some(chosen) = field(item, "chosen") {
        lines.push(format!("Chosen: {chosen:?}"));
    }
    if let Some(key) = field(&parsed, "decisionKey") {
        if key.len() != 64
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(UNCONFIRMED.into());
        }
        lines.push(format!("Decision key: {key:?}"));
    }
    Ok(Output {
        data,
        text: lines.join("\n"),
        warning: None,
    })
}
