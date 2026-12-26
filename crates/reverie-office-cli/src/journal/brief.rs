//! Render the employee's memory brief for a person, script or SessionStart hook.
use crate::{OfficeRequest, Origin, ReadError, RequestMethod, connection, frames};
use clap::ValueEnum;
use reverie_contracts::office_hook::{MAX_SESSION_START_UNITS, SessionStartContext};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{
    io::{self, Write},
    process::ExitCode,
};

pub const PATH: &str = "/api/agent/memory-brief";
const MAX_REPLY: u64 = 256 * 1024;
const UNREADABLE: &str = "Your memory: your memory brief could not be read at session start, so do not act on what you think you remember of earlier work. Say that your memory is unavailable; your journal is still on the office server, so check it again with `reverie agent journal recall \"<topic>\"` before relying on an earlier decision.";

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Hook {
    #[value(name = "SessionStart")]
    SessionStart,
}

#[derive(Clone, Copy)]
enum Format {
    Text,
    Json,
    Hook,
}

#[derive(Serialize)]
struct Output {
    kind: &'static str,
    status: u8,
    output: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Response<'a> {
    success: Option<bool>,
    #[serde(borrow)]
    data: Option<&'a RawValue>,
    error: Option<String>,
    #[serde(rename = "errorCode")]
    code: Option<String>,
}

#[derive(Deserialize)]
struct Text {
    text: Box<RawValue>,
}

impl Format {
    fn new(json: bool, hook: Option<Hook>) -> Self {
        match (json, hook) {
            (_, Some(Hook::SessionStart)) => Self::Hook,
            (true, None) => Self::Json,
            (false, None) => Self::Text,
        }
    }

    fn received(self, status: u16, raw: &str) -> Output {
        if raw.len() as u64 > MAX_REPLY {
            return self.unavailable("Memory brief unavailable.");
        }
        let response = serde_json::from_str::<Response<'_>>(raw).ok();
        if status == 403
            && response.as_ref().and_then(|row| row.code.as_deref()) == Some("JOURNAL_UNAVAILABLE")
            && matches!(self, Self::Hook)
        {
            return Output::success(None);
        }
        if status == 200
            && let Some(Response {
                success: Some(true),
                data: Some(data),
                ..
            }) = response
        {
            return self.loaded(data);
        }
        let message = response.and_then(|row| row.error).unwrap_or_else(|| {
            if status == 0 {
                "Memory brief unavailable.".to_owned()
            } else {
                format!("journal request failed ({status})")
            }
        });
        self.unavailable(&message)
    }

    fn loaded(self, data: &RawValue) -> Output {
        let text = serde_json::from_str::<Text>(data.get())
            .ok()
            .and_then(|value| reverie_contracts::js_json::parse(value.text.get(), 1).ok())
            .and_then(|value| match value {
                reverie_contracts::js_json::Value::String(units)
                    if units.len() <= MAX_SESSION_START_UNITS =>
                {
                    Some(String::from_utf16_lossy(&units))
                }
                _ => None,
            });
        let Some(text) = text else {
            return self.unavailable("Memory brief unavailable.");
        };
        let text: String = text
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect();
        Output::success(Some(match self {
            Self::Text => text,
            Self::Json => format!(r#"{{"success":true,"data":{data}}}"#),
            Self::Hook => hook(&text),
        }))
    }

    fn unavailable(self, message: &str) -> Output {
        let message: String = message.chars().filter(|c| !c.is_control()).collect();
        match self {
            Self::Text => Output {
                status: 4,
                error: Some(message),
                ..Output::success(None)
            },
            Self::Json => Output {
                status: 4,
                ..Output::success(Some(json!({"success":false,"error":message}).to_string()))
            },
            Self::Hook => Output::success(Some(hook(UNREADABLE))),
        }
    }
}

impl Output {
    fn success(text: Option<String>) -> Self {
        Self {
            kind: "done",
            status: 0,
            output: text,
            error: None,
        }
    }

    fn print(self) -> ExitCode {
        if let Some(text) = self.output
            && writeln!(io::stdout().lock(), "{text}").is_err()
        {
            return ExitCode::from(4);
        }
        if let Some(error) = self.error {
            eprintln!("{error}");
        }
        ExitCode::from(self.status)
    }
}

fn hook(text: &str) -> String {
    serde_json::to_string(&SessionStartContext::new(text.into()))
        .expect("fixed SessionStart fields serialize")
}

pub(crate) fn command(
    json: bool,
    hook: Option<Hook>,
    human: bool,
    origin: Origin<'_>,
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    let format = Format::new(json, hook);
    if human {
        return format
            .unavailable("The memory brief requires a laptop identity.")
            .print();
    }
    let Ok((base, credentials)) = connection(false, origin) else {
        return format
            .unavailable("The memory brief requires a laptop identity and valid Office URL.")
            .print();
    };
    let outcome = request(OfficeRequest {
        method: RequestMethod::Get,
        url: &format!("{base}{PATH}"),
        headers: &credentials.headers,
        body: None,
    });
    match outcome {
        Ok(raw) => format.received(200, &raw),
        Err(ReadError::Api(403, message)) if message == "journal unavailable for this caller" => {
            format.received(403, r#"{"errorCode":"JOURNAL_UNAVAILABLE","error":"journal unavailable for this caller"}"#)
        }
        Err(ReadError::Status(status)) => format.received(status, ""),
        Err(ReadError::Api(_, message)) => format.unavailable(&message),
        Err(ReadError::Unavailable) => format.received(0, ""),
    }
    .print()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    json: bool,
    hook_event: Option<String>,
}

#[derive(Deserialize)]
struct WireResponse {
    status: u16,
    raw: String,
}

pub fn protocol() -> ExitCode {
    let mut input = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let Some(options) = frames::receive::<Options>(&mut input, 4096) else {
        return ExitCode::from(2);
    };
    let format = match options.hook_event.as_deref() {
        None => Format::new(options.json, None),
        Some("SessionStart") => Format::Hook,
        Some(_) => {
            return protocol_output(
                &mut stdout,
                Format::new(options.json, None)
                    .unavailable("The memory brief is a SessionStart hook only."),
            );
        }
    };
    let step: Value =
        json!({"kind":"request", "path":PATH, "bounds":{"maxBytes":MAX_REPLY,"deadlineMs":10000}});
    if writeln!(stdout, "{step}")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return ExitCode::from(4);
    }
    let output = frames::receive::<WireResponse>(&mut input, MAX_REPLY + 8192).map_or_else(
        || format.received(0, ""),
        |row| format.received(row.status, &row.raw),
    );
    protocol_output(&mut stdout, output)
}

fn protocol_output(stdout: &mut impl Write, output: Output) -> ExitCode {
    let outcome = serde_json::to_writer(&mut *stdout, &output);
    if outcome.is_err() || writeln!(stdout).is_err() || stdout.flush().is_err() {
        return ExitCode::from(4);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_same_bounded_brief_for_people_and_hooks() {
        let fixture = r#"{"success":true,"data":{"text":"Recall #3\nBefore starting, check the Board.\u001b","total":1}}"#;
        let text = "Recall #3\nBefore starting, check the Board.";
        let line = Format::Text.received(200, fixture);
        assert_eq!(line.output.as_deref(), Some(text));
        let envelope = Format::Hook.received(200, fixture).output.unwrap();
        let value: Value = serde_json::from_str(&envelope).unwrap();
        assert_eq!(value["hookSpecificOutput"]["additionalContext"], text);
        assert_eq!(value["hookSpecificOutput"]["hookEventName"], "SessionStart");
        assert!(
            Format::Json
                .received(200, fixture)
                .output
                .unwrap()
                .contains(r#""total":1"#)
        );

        let denied = r#"{"success":false,"errorCode":"JOURNAL_UNAVAILABLE"}"#;
        assert_eq!(Format::Hook.received(403, denied).output, None);
        let down = Format::Hook.received(503, denied).output.unwrap();
        assert_eq!(down, hook(UNREADABLE));
        let large =
            json!({"success":true,"data":{"text":"🙂".repeat(MAX_SESSION_START_UNITS / 2 + 1)}});
        assert_eq!(Format::Text.received(200, &large.to_string()).status, 4);
        assert_eq!(Format::Text.received(403, denied).status, 4);
    }
}
