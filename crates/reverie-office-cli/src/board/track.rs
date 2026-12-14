//! Forward PR observations to the Board and render the server's checked record.
mod input;

use super::write::{Client, board_data, card_path, exact_card, revision, write_error};
use crate::{OfficeRequest, Origin, ReadError, RequestMethod, connection};
use clap::Subcommand;
use input::{Applied, Ci, Gate, Head, Identify, Review};
use reverie_contracts::board_state::track::{Command, View};
use serde_json::json;
use std::{
    io::{self, Write},
    process::ExitCode,
};

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Show the track record of one exact card.
    Show { id: String },
    /// Set the repository and pull request number once.
    Identify(Identify),
    /// Record the new head. The Office supersedes earlier reviews.
    Head(Head),
    /// Review the current head. Text reviews bind an exact body digest.
    Review(Box<Review>),
    /// Record an applied body and exit 4 if it lacked approval.
    Applied(Applied),
    /// Record a gate on the current head.
    Gate(Gate),
    /// Record an observed CI result for the current head.
    Ci(Ci),
}

pub(crate) struct Output {
    pub(crate) data: String,
    pub(crate) text: String,
    pub(crate) warning: Option<String>,
}

type Result<T> = std::result::Result<T, String>;
type SendResult = std::result::Result<String, ReadError>;
const INVALID: &str =
    "The Office did not confirm a valid track record. Read the card before retrying.";
const EMPTY: &str = "No track record yet.";

pub(crate) fn entry(
    action: &Action,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    request: impl FnMut(OfficeRequest<'_>) -> SendResult,
) -> ExitCode {
    let result = connection(human, origin)
        .map_err(message)
        .and_then(|(base, credentials)| {
            run(
                action,
                &base,
                credentials.headers,
                credentials.session.is_some(),
                request,
            )
        });
    match result {
        Ok(Output {
            data,
            text,
            warning,
        }) => {
            if writeln!(io::stdout().lock(), "{}", if json { data } else { text }).is_err() {
                return ExitCode::from(4);
            }
            if let Some(warning) = warning {
                if !json {
                    eprintln!("reverie: {warning}");
                }
                return ExitCode::from(4);
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            if json {
                let _ = writeln!(
                    io::stdout().lock(),
                    "{}",
                    json!({"success":false,"error":error})
                );
            } else {
                eprintln!("reverie: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn run(
    action: &Action,
    base: &str,
    headers: Vec<(&'static str, String)>,
    worker: bool,
    send: impl FnMut(OfficeRequest<'_>) -> SendResult,
) -> Result<Output> {
    let mut client = Client::new(base, headers, worker, send);
    match action {
        Action::Show { id } => show(&mut client, id),
        _ => save(&mut client, action.change()?),
    }
}

fn show<Send: FnMut(OfficeRequest<'_>) -> SendResult>(
    client: &mut Client<'_, Send>,
    id: &str,
) -> Result<Output> {
    let reply = client
        .request(RequestMethod::Get, &card_path(id).map_err(message)?, None)
        .map_err(refusal)?;
    let (_, data) = board_data(&reply).map_err(message)?;
    let card = exact_card(&data, Some(id)).map_err(message)?;
    revision(&data).map_err(message)?;
    if let Some(track) = card.get("track") {
        let view = View::checked(track).map_err(|_| INVALID)?;
        let text = view.lines().map_err(|_| INVALID)?.join("\n");
        return Ok(Output {
            data: view.into_json(),
            text,
            warning: None,
        });
    }
    Ok(Output {
        data: "null".into(),
        text: EMPTY.into(),
        warning: None,
    })
}

fn save<Send: FnMut(OfficeRequest<'_>) -> SendResult>(
    client: &mut Client<'_, Send>,
    input: input::Change<'_>,
) -> Result<Output> {
    let path = format!("{}/track", card_path(&input.target.id).map_err(message)?);
    let mut body = input.body;
    if let Some(revision) = input.target.if_rev {
        body["ifRev"] = json!(revision);
    }
    let mut wire = validate(&body)?;
    if let Some(source) = input.source {
        body["source"] = client.source(source).map_err(message)?;
        wire = validate(&body)?;
    }
    client.add_origin().map_err(message)?;
    let reply = client
        .request(RequestMethod::Post, &path, Some(&wire))
        .map_err(refusal)?;
    write_output(&reply, &input.target.id, &body)
}

fn validate(body: &serde_json::Value) -> Result<String> {
    Command::parse(&body.to_string())
        .map(|command| command.fields())
        .map_err(|error| error.message)
}

fn write_output(reply: &str, id: &str, body: &serde_json::Value) -> Result<Output> {
    let (wire, data) = board_data(reply).map_err(message)?;
    let card = exact_card(&data, Some(id)).map_err(message)?;
    let view = View::checked(card.get("track").ok_or(INVALID)?).map_err(|_| INVALID)?;
    let warning = if body["op"] == "applied" {
        let head = body["head"].as_str().ok_or(INVALID)?;
        let digest = body["bodySha256"].as_str().ok_or(INVALID)?;
        (!view.applied(head, digest).ok_or(INVALID)?).then(|| {
            format!(
                "body {} is not the body a current text GO approved",
                &digest[..8]
            )
        })
    } else {
        None
    };
    let rev = revision(&data).map_err(message)?;
    let mut text = format!("{id} track updated (rev {rev})");
    for line in view.lines().map_err(|_| INVALID)? {
        text.push_str("\n  ");
        text.push_str(&line);
    }
    Ok(Output {
        data: wire,
        text,
        warning,
    })
}

fn refusal(error: ReadError) -> String {
    match error {
        ReadError::Api(_, detail) => detail,
        error => message(write_error(error)),
    }
}

fn message((_, message): (&'static str, &'static str)) -> String {
    message.into()
}
