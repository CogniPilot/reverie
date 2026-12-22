//! One exact notice disposition, shared by both employee command entry points.
mod bulk;
mod history;
pub(crate) use history::Options as HistoryOptions;
#[cfg(test)]
mod tests;
use super::{Request, directory_request, discovery, exact_request, segment_allowed, wire};
use crate::{
    OfficeRequest, Origin, ReadError, RequestMethod, chat_failure, connection,
    frames::{MAX_RESPONSE, receive},
    report,
};
use clap::Args;
use reverie_contracts::chat_notice::{Disposition, RESOLVE_PATH, ReadPointer, ResolveRequest};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, Write},
    process::ExitCode,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    message: String,
    room: Option<String>,
    #[serde(default)]
    stale: bool,
    superseded_by: Option<String>,
}

#[derive(Args)]
pub(crate) struct HandleOptions {
    /// Exact message ID from a notice.
    #[arg(required_unless_present = "before")]
    message: Option<String>,
    /// Channel name or ID. Required when selecting by time.
    #[arg(short = 'r', long)]
    room: Option<String>,
    /// Set aside notices older than 72 hours.
    #[arg(long, conflicts_with = "superseded_by")]
    stale: bool,
    /// Record a visible replacement for this notice in the same room.
    #[arg(long, value_name = "MESSAGE_ID", conflicts_with = "before")]
    superseded_by: Option<String>,
    /// Select pending notices before this epoch-millisecond or ISO 8601 time.
    #[arg(long, requires = "room", conflicts_with = "message")]
    before: Option<String>,
    /// Include human messages in a stale selection.
    #[arg(long, requires_all = ["before", "stale"])]
    owner: bool,
    /// Preview the selection.
    #[arg(long, requires = "before")]
    dry_run: bool,
}

impl HandleOptions {
    fn command(self) -> Option<Command> {
        match (self.message, self.before) {
            (Some(message), None) => Some(Command::Exact(Options {
                message,
                room: self.room,
                stale: self.stale,
                superseded_by: self.superseded_by,
            })),
            (None, Some(before)) => Some(Command::Before(bulk::Options {
                before,
                room: self.room,
                stale: self.stale,
                owner: self.owner,
                dry_run: self.dry_run,
                now: jiff::Timestamp::now().as_millisecond(),
            })),
            _ => None,
        }
    }
}

impl Options {
    fn disposition(&self) -> Option<Disposition> {
        if !segment_allowed(&self.message) {
            return None;
        }
        match (self.stale, self.superseded_by.as_deref()) {
            (true, None) => Some(Disposition::Stale),
            (false, None) => Some(Disposition::Handled),
            (false, Some(other)) if segment_allowed(other) && other != self.message => {
                Some(Disposition::Superseded)
            }
            _ => None,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Reference {
    room_id: String,
    message_id: String,
    digest: String,
}

impl Reference {
    fn matches(&self, room: &str, message: &str) -> bool {
        self.room_id == room
            && self.message_id == message
            && self.digest.len() == 64
            && self.digest.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ProofKind {
    ExactRead,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Proof {
    kind: ProofKind,
    recorded_at: u64,
}

#[derive(Deserialize, Serialize)]
struct Attention {
    disposition: Disposition,
    proof: Proof,
    #[serde(skip_serializing_if = "Option::is_none")]
    replacement: Option<Reference>,
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    source: Reference,
    attention: Attention,
}

impl Receipt {
    fn confirms(&self, input: &ResolveRequest) -> bool {
        self.source.matches(&input.room_id, &input.message_id)
            && self.attention.disposition == input.disposition
            && match (&self.attention.replacement, &input.replacement) {
                (None, None) => true,
                (Some(receipt), Some(request)) => {
                    receipt.matches(&request.room_id, &request.message_id)
                }
                _ => false,
            }
    }
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    data: Receipt,
}

type Call = Result<(u16, String), String>;

fn get_pointer(
    room: &str,
    message: &str,
    mut call: impl FnMut(Request) -> Call,
) -> Result<ReadPointer, String> {
    let (status, raw) = call(exact_request(room, message))?;
    let data = wire::successful_data(status, &raw)?;
    let (_, read_token) = wire::exact_pointer(&data, room, message)
        .ok_or("Office did not confirm the exact notice reference")?;
    Ok(ReadPointer {
        room_id: room.to_owned(),
        message_id: message.to_owned(),
        read_token,
    })
}

fn run(
    options: Options,
    mut call: impl FnMut(Request) -> Call,
) -> Result<(Receipt, String), String> {
    let disposition = options
        .disposition()
        .ok_or("Use an exact message ID and either --stale or a distinct --superseded-by ID")?;
    let selector = options.room.as_deref().filter(|room| !room.is_empty());
    let (status, raw) = call(directory_request(false, selector))?;
    let room = discovery::resolve(&wire::successful_data(status, &raw)?, selector)?;
    let receipt = resolve(
        &room.id,
        &options.message,
        disposition,
        options.superseded_by.as_deref(),
        call,
    )?;
    let text = format!(
        "Notice {:?} {}. This records your attention disposition.",
        options.message,
        disposition.as_str()
    );
    Ok((receipt, text))
}

fn resolve(
    room: &str,
    message: &str,
    disposition: Disposition,
    replacement: Option<&str>,
    mut call: impl FnMut(Request) -> Call,
) -> Result<Receipt, String> {
    let source = get_pointer(room, message, &mut call)?;
    let replacement = replacement
        .map(|id| get_pointer(room, id, &mut call))
        .transpose()?;
    apply(
        &ResolveRequest {
            room_id: source.room_id,
            message_id: source.message_id,
            read_token: source.read_token,
            disposition,
            replacement,
        },
        call,
    )
}

fn apply(input: &ResolveRequest, mut call: impl FnMut(Request) -> Call) -> Result<Receipt, String> {
    let unconfirmed =
        "Notice resolution unconfirmed. Inspect its current disposition before retrying.";
    let body = serde_json::to_string(input).map_err(|_| "Invalid notice request")?;
    let (status, raw) = call(Request {
        path: RESOLVE_PATH.to_owned(),
        query: Vec::new(),
        body: Some(body),
    })
    .map_err(|_| unconfirmed)?;
    match status {
        401 | 403 => return Err("Office refused this identity or action".to_owned()),
        404 => return Err("No eligible notice for this recipient".to_owned()),
        409 => {
            return Err(
                "Notice or exact-read proof changed. Inspect the source before retrying."
                    .to_owned(),
            );
        }
        400 if input.disposition == Disposition::Stale => {
            return Err(
                "Office refused to set this notice aside. It must be at least 72 hours old."
                    .to_owned(),
            );
        }
        200 => {}
        _ => return Err(unconfirmed.to_owned()),
    }
    serde_json::from_str::<Envelope>(&raw)
        .ok()
        .filter(|reply| reply.success && reply.data.confirms(input))
        .map(|reply| reply.data)
        .ok_or_else(|| unconfirmed.to_owned())
}

pub(crate) fn handle(
    options: HandleOptions,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    call: impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    match options.command() {
        Some(command) => entry(command, json, human, origin, call),
        None => chat_failure(json, "usage", "Use an exact message ID or --before", 2),
    }
}

pub(crate) fn pending(
    options: HistoryOptions,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    call: impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    entry(Command::History(options), json, human, origin, call)
}

fn entry(
    command: Command,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    mut call: impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    if human {
        return chat_failure(
            json,
            "employee_required",
            "Chat notices require a laptop identity",
            3,
        );
    }
    let (base, credentials) = match connection(false, origin) {
        Ok(connection) => connection,
        Err((code, error)) => return chat_failure(json, code, error, 3),
    };
    let error_code = if matches!(command, Command::History(_)) {
        "notice_history_failed"
    } else {
        "notice_resolution_failed"
    };
    match command.run(|step| {
        let result = call(OfficeRequest {
            method: if step.body.is_some() {
                RequestMethod::Post
            } else {
                RequestMethod::Get
            },
            url: &format!("{base}{}", step.suffix()),
            headers: &credentials.headers,
            body: step.body.as_deref(),
        });
        match result {
            Ok(raw) => Ok((200, raw)),
            Err(ReadError::Status(status) | ReadError::Api(status, _)) => {
                Ok((status, String::new()))
            }
            Err(ReadError::Unavailable) => Err("Office request was not confirmed".to_owned()),
        }
    }) {
        Ok(output) => {
            let status = report(Ok((output.data.to_string(), output.text)), json, false);
            if output.partial && status == ExitCode::SUCCESS {
                ExitCode::from(4)
            } else {
                status
            }
        }
        Err(error) => chat_failure(json, error_code, &error, 4),
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Command {
    Exact(Options),
    Before(bulk::Options),
    History(history::Options),
}

#[derive(Serialize)]
struct Output {
    data: Box<serde_json::value::RawValue>,
    text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    partial: bool,
}

impl Command {
    fn run(self, call: impl FnMut(Request) -> Call) -> Result<Output, String> {
        match self {
            Self::Exact(options) => {
                let (data, text) = run(options, call)?;
                Ok(Output {
                    data: serde_json::value::to_raw_value(&data)
                        .map_err(|_| "Invalid notice receipt")?,
                    text,
                    partial: false,
                })
            }
            Self::Before(options) => bulk::run(options, call),
            Self::History(options) => history::run(options, call),
        }
    }
}

fn exchange(mut input: impl BufRead, mut output: impl Write, command: Command) -> Option<()> {
    let mut transport_closed = false;
    let result = command.run(|step| {
        let frame = (|| {
            writeln!(output, "{}", wire::request_json(step)).ok()?;
            output.flush().ok()?;
            receive::<super::protocol::Response>(&mut input, MAX_RESPONSE)
        })();
        transport_closed = frame.is_none();
        frame
            .map(|frame| (frame.status, frame.raw))
            .ok_or_else(String::new)
    });
    if transport_closed {
        return None;
    }
    let reply = match result {
        Ok(output) => format!(
            r#"{{"kind":"done","output":{}}}"#,
            serde_json::to_string(&output).ok()?
        ),
        Err(error) => serde_json::json!({"kind":"done","error":error}).to_string(),
    };
    writeln!(output, "{reply}").ok()?;
    output.flush().ok()
}

/// Run one native notice command over the installed agent's HTTP transport.
pub fn protocol_entry() -> ExitCode {
    let mut input = io::stdin().lock();
    let Some(command) = receive::<Command>(&mut input, 4096) else {
        return ExitCode::from(2);
    };
    if exchange(input, io::stdout().lock(), command).is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    }
}
