//! Use the same Clap command when the installed agent supplies the HTTP transport.
use super::{super::Card, Output, run};
use crate::{
    Action, Args, OfficeRequest, ReadError,
    board::{self, decision, import, track},
    frames::{MAX_RESPONSE, receive},
};
use clap::Parser;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, Write},
    process::ExitCode,
};

const MAX_OPTIONS: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invocation {
    args: Vec<String>,
    worker: bool,
    #[serde(default)]
    track: bool,
    group: Option<Group>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Group {
    Card,
    Track,
    Decision,
    Schedule,
}

impl Group {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Card => "card",
            Self::Track => "track",
            Self::Decision => "decision",
            Self::Schedule => "schedule",
        }
    }
}

#[derive(Deserialize)]
struct Response {
    status: u16,
    raw: String,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Event<'a> {
    Request {
        path: &'a str,
        method: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        body: Option<&'a str>,
        #[serde(rename = "timeoutMs", skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
    Done {
        data: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    Refused {
        error: String,
    },
}

fn send(output: &mut impl Write, event: Event<'_>) -> io::Result<()> {
    serde_json::to_writer(&mut *output, &event)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn exchange(
    input: &mut impl BufRead,
    output: &mut impl Write,
    invocation: Invocation,
) -> io::Result<()> {
    let group = invocation.group.unwrap_or(if invocation.track {
        Group::Track
    } else {
        Group::Card
    });
    let group = group.as_str();
    let args = ["reverie", "board", group]
        .into_iter()
        .chain(invocation.args.iter().map(String::as_str));
    let base = "http://reverie.local";
    let forward = |request: OfficeRequest<'_>| request_response(input, output, base, request);
    let result = match Args::try_parse_from(args) {
        Ok(Args {
            command: Action::Board(board::Action::Card(card)),
            ..
        }) if !matches!(card, Card::Show { .. }) => {
            run(&card, base, Vec::new(), invocation.worker, forward)
                .map(|(data, text)| Output {
                    data,
                    text,
                    warning: None,
                })
                .map_err(|(_, error)| error.into())
        }
        Ok(Args {
            command: Action::Board(board::Action::Track(action)),
            ..
        }) => track::run(&action, base, Vec::new(), invocation.worker, forward),
        Ok(Args {
            command: Action::Board(board::Action::Decision(action)),
            ..
        }) => decision::run(&action, base, Vec::new(), invocation.worker, forward),
        Ok(Args {
            command: Action::Board(action @ board::Action::Schedule(_)),
            ..
        }) => match import::files(&action) {
            Some(files) => import::run(&files, base, Vec::new(), invocation.worker, forward),
            None => Err("Use a Board schedule import command".into()),
        },
        Ok(_) => Err("Use a Board card write, decision or PR tracking command".into()),
        Err(error) => Err(error.to_string()),
    };
    send(
        output,
        match result {
            Ok(Output {
                data,
                text,
                warning,
            }) => Event::Done {
                data,
                text,
                warning,
            },
            Err(error) => Event::Refused { error },
        },
    )
}

fn request_response(
    input: &mut impl BufRead,
    output: &mut impl Write,
    base: &str,
    request: OfficeRequest<'_>,
) -> Result<String, ReadError> {
    let path = request
        .url
        .strip_prefix(base)
        .ok_or(ReadError::Unavailable)?;
    send(
        output,
        Event::Request {
            path,
            method: request.method.as_str(),
            body: request.body,
            timeout_ms: request
                .extended_timeout_seconds()
                .map(|seconds| seconds * 1000),
        },
    )
    .map_err(|_| ReadError::Unavailable)?;
    let Response { status, raw } = receive(input, MAX_RESPONSE).ok_or(ReadError::Unavailable)?;
    if (200..300).contains(&status) {
        Ok(raw)
    } else {
        Err(ReadError::from_response(status, &raw))
    }
}

pub(crate) fn run_protocol() -> ExitCode {
    let mut input = io::stdin().lock();
    let Some(invocation) = receive(&mut input, MAX_OPTIONS) else {
        return ExitCode::from(2);
    };
    if exchange(&mut input, &mut io::stdout().lock(), invocation).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn stale_tag_write_forwards_one_patch_and_keeps_legacy_utf16() {
        let card = r#"{"success":true,"data":{"rev":7,"item":{"id":"i:card","title":"Card","status":"todo","tags":["\ud800","ready","ready"]}}}"#;
        let input = format!(
            "{}\n{}\n",
            json!({"status":200,"raw":card}),
            json!({"status":409,"raw":""})
        );
        let mut output = Vec::new();
        exchange(
            &mut input.as_bytes(),
            &mut output,
            Invocation {
                args: ["tag", "i:card", "review"].map(str::to_owned).to_vec(),
                worker: true,
                track: false,
                group: None,
            },
        )
        .unwrap();
        let text = String::from_utf8(output).unwrap();
        let frames: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(frames.len(), 3);
        assert_eq!(
            frames[0],
            json!({"kind":"request","path":"/api/board/issues/i%3Acard","method":"GET"})
        );
        assert_eq!(frames[1]["method"], "PATCH");
        assert_eq!(
            frames[1]["body"],
            r#"{"ifRev":7,"tags":["\ud800","ready","review"]}"#
        );
        assert_eq!(frames[2]["kind"], "refused");
        assert!(frames[2]["error"].as_str().unwrap().contains("revision"));
    }
}
