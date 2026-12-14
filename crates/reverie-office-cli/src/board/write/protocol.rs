//! Use the same Clap command when the installed agent supplies the HTTP transport.
use super::{super::Card, run};
use crate::{
    Action, Args, ReadError, board,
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
    },
    Done {
        data: String,
        text: String,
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
    let args = ["reverie", "board", "card"]
        .into_iter()
        .chain(invocation.args.iter().map(String::as_str));
    match Args::try_parse_from(args) {
        Ok(Args {
            command: Action::Board(board::Action::Card(card)),
            ..
        }) if !matches!(card, Card::Show { .. }) => {
            let base = "http://reverie.local";
            let result = run(&card, base, Vec::new(), invocation.worker, |request| {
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
                    },
                )
                .map_err(|_| ReadError::Unavailable)?;
                let Response { status, raw } =
                    receive(input, MAX_RESPONSE).ok_or(ReadError::Unavailable)?;
                if (200..300).contains(&status) {
                    Ok(raw)
                } else {
                    Err(ReadError::Status(status))
                }
            });
            send(
                output,
                match result {
                    Ok((data, text)) => Event::Done { data, text },
                    Err((_, error)) => Event::Refused {
                        error: error.into(),
                    },
                },
            )
        }
        Ok(_) => send(
            output,
            Event::Refused {
                error: "Use a Board card write command".into(),
            },
        ),
        Err(error) => send(
            output,
            Event::Refused {
                error: error.to_string(),
            },
        ),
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
