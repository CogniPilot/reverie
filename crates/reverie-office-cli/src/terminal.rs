//! Owner terminal control and live output over the Office API.
mod events;

use super::{
    Credentials, Failure, INVALID, OfficeRequest, Origin, ReadError, RequestMethod, Result,
    WatchRequest, chat_failure, connection, encode_component, request_origin,
};
use anstyle_parse::{Parser, Perform};
use clap::{Subcommand, ValueEnum};
use reverie_contracts::{
    js_json,
    terminal_api::{
        INPUT_HOLD_SUFFIX, INPUT_RECEIPT_SUFFIX, INPUT_SUFFIX, INVENTORY_PATH, InputHoldState,
        MAX_INPUT_UNITS, MAX_OUTPUT_MATCH_UNITS, PROVIDER_HOLD_SUFFIX, ProviderHoldKind,
        ProviderObservation, ProviderReconcileRequest, RESIZE_SUFFIX, ReleaseTerminalInput,
        ResizeRequest, ResizeResponse, ResizeViewport, SESSION_PREFIX, SHELL_RECOVER_SUFFIX,
        SHELL_SUFFIX, SNAPSHOT_SUFFIX, STREAM_SUFFIX, ShellRecovery, TerminalInputHold,
        TerminalOutputWait, TerminalSignalWaitResult, WAIT_OUTPUT_SUFFIX, WAIT_SIGNAL_SUFFIX,
        browser::{INPUT_PROTOCOL_HEADER, INPUT_PROTOCOL_VERSION},
        input_fingerprint, valid_input_operation_id, valid_input_tag,
    },
};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use serde_json::{json, value::RawValue};
use std::{
    borrow::Cow,
    fmt::Write as _,
    io::{self, Write},
    process::ExitCode,
};

#[derive(Subcommand)]
pub(super) enum Action {
    /// List terminal labels and session IDs visible to the owner.
    List,
    /// Explain what is holding terminal input or provider recovery.
    Status { session_id: String },
    /// Open the shell for an existing local Shell tab.
    Shell {
        session_id: String,
        /// Recover a confirmed pre-existing launch after an interrupted metadata write.
        #[arg(long)]
        recover: bool,
    },
    /// Recheck a provider hold or confirm what the terminal shows.
    #[command(
        after_help = "Use terminal show or the live terminal before choosing running or not-running."
    )]
    Reconcile {
        session_id: String,
        #[arg(long, value_enum, default_value_t = Observation::Auto)]
        observation: Observation,
    },
    /// Read recent local scrollback as plain text or JSON.
    Show {
        session_id: String,
        /// Maximum scrollback lines to request. The Office may apply a lower cap.
        #[arg(long, default_value_t = 80, value_parser = clap::value_parser!(u32).range(1..=5000))]
        lines: u32,
    },
    /// Follow new local output until the stream closes or you press Ctrl-C.
    #[command(
        after_help = "Output starts at the time you connect. Use show to read earlier lines.\nWith --json, each line is a versioned ready, output, or closed event."
    )]
    Watch { session_id: String },
    /// Wait for literal text to appear in a local terminal.
    #[command(
        after_help = "Use a unique marker for each operation. The terminal can repaint earlier output. Exit code 4 means the wait timed out or the pane closed."
    )]
    WaitOutput {
        session_id: String,
        /// Literal substring to look for.
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        r#match: String,
        /// Ignore differences in case.
        #[arg(long)]
        nocase: bool,
        /// Search recent scrollback before following new output.
        #[arg(long)]
        from_buffer: bool,
        /// Requested wait in milliseconds. The Office applies its configured bounds.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        timeout_ms: Option<u32>,
    },
    /// Wait for a new report from the confirmed local provider.
    #[command(after_help = "Exit code 4 means the wait timed out or the provider changed.")]
    Wait {
        session_id: String,
        /// Provider signals to wait for, separated by commas.
        #[arg(long, value_enum, value_delimiter = ',', default_value = "stop")]
        until: Vec<WaitFor>,
        /// Requested wait in milliseconds. The Office applies its configured bounds.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        timeout_ms: Option<u32>,
    },
    /// Change the terminal size and show the actual dimensions applied by the Office.
    Resize {
        session_id: String,
        /// Requested width in terminal columns (1–500).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=500))]
        cols: u32,
        /// Requested height in terminal rows (1–200).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=200))]
        rows: u32,
    },
    /// Type text or submit a prompt in a registered local terminal.
    #[command(
        after_help = "For --submit, save the printed request ID. Use terminal receipt SESSION_ID --submit --request-id ID --text TEXT to check the original input. Include --if-idle if it was used."
    )]
    Send {
        session_id: String,
        /// Text to type. Line endings are passed through.
        #[arg(long, allow_hyphen_values = true)]
        text: String,
        /// Submit to the focused, empty Claude or Codex composer and check the receipt.
        #[arg(long)]
        submit: bool,
        /// Submit only while the provider shows a focused, idle composer with no draft.
        #[arg(long, requires = "submit")]
        if_idle: bool,
        /// After submitting, wait for a new provider stop or blocked report.
        #[arg(long, value_enum, value_delimiter = ',', requires = "submit")]
        wait: Vec<WaitFor>,
        /// Provider wait time in milliseconds. The Office applies its configured bounds.
        #[arg(long, requires = "wait", value_parser = clap::value_parser!(u32).range(1..))]
        timeout_ms: Option<u32>,
        /// An original request ID. Omit it to create a new operation.
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Inspect an input receipt using the original request ID and text.
    Receipt {
        session_id: String,
        #[arg(long)]
        request_id: String,
        #[arg(long, allow_hyphen_values = true)]
        text: String,
        /// Include this flag if the original send used --submit.
        #[arg(long)]
        submit: bool,
        /// Include this flag if the original send used --if-idle.
        #[arg(long, requires = "submit")]
        if_idle: bool,
    },
    /// Show any uncertain input that is blocking this terminal.
    InputHold { session_id: String },
    /// Release the original hold after checking the terminal.
    #[command(
        after_help = "The earlier delivery stays unconfirmed and its request cannot be replayed. Get the operation ID with terminal input-hold."
    )]
    ReleaseInput {
        session_id: String,
        /// The operation ID shown by terminal input-hold.
        #[arg(long)]
        operation_id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Observation {
    /// Ask the Office to check the registered pane.
    Auto,
    /// Confirm the provider is running in this pane.
    Running,
    /// Report that the provider is absent and hold input.
    NotRunning,
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum WaitFor {
    /// The provider completed a turn.
    Stop,
    /// The provider is waiting for a permission or question response.
    Blocked,
}

impl WaitFor {
    fn label(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Blocked => "blocked",
        }
    }
}

impl From<Observation> for ProviderObservation {
    fn from(value: Observation) -> Self {
        match value {
            Observation::Auto => Self::Auto,
            Observation::Running => Self::Running,
            Observation::NotRunning => Self::NotRunning,
        }
    }
}

impl Action {
    fn path(&self) -> Result<String> {
        match self {
            Self::List => Ok(INVENTORY_PATH.into()),
            Self::Shell {
                session_id,
                recover,
            } => terminal_path(
                session_id,
                if *recover {
                    SHELL_RECOVER_SUFFIX
                } else {
                    SHELL_SUFFIX
                },
            ),
            Self::Status { session_id } | Self::Reconcile { session_id, .. } => {
                terminal_path(session_id, PROVIDER_HOLD_SUFFIX)
            }
            Self::Show { session_id, lines } => {
                let mut path = terminal_path(session_id, SNAPSHOT_SUFFIX)?;
                let _ = write!(path, "?full=1&lines={lines}");
                Ok(path)
            }
            Self::Watch { session_id } => terminal_path(session_id, STREAM_SUFFIX),
            Self::WaitOutput {
                session_id,
                r#match,
                nocase,
                from_buffer,
                timeout_ms,
            } => {
                let mut path = terminal_path(session_id, WAIT_OUTPUT_SUFFIX)?;
                path.push_str("?match=");
                encode_component(&mut path, r#match);
                if *nocase {
                    path.push_str("&nocase=1");
                }
                if *from_buffer {
                    path.push_str("&from=buffer");
                }
                if let Some(timeout) = timeout_ms {
                    let _ = write!(path, "&timeout={timeout}");
                }
                Ok(path)
            }
            Self::Wait {
                session_id,
                until,
                timeout_ms,
            } => {
                let mut path = terminal_path(session_id, WAIT_SIGNAL_SUFFIX)?;
                path.push_str("?fresh=1&until=");
                let signals = until
                    .iter()
                    .map(|signal| signal.label())
                    .collect::<Vec<_>>();
                path.push_str(&signals.join(","));
                if let Some(timeout) = timeout_ms {
                    let _ = write!(path, "&timeout={timeout}");
                }
                Ok(path)
            }
            Self::Resize { session_id, .. } => terminal_path(session_id, RESIZE_SUFFIX),
            Self::Send { session_id, .. } => terminal_path(session_id, INPUT_SUFFIX),
            Self::InputHold { session_id } | Self::ReleaseInput { session_id, .. } => {
                terminal_path(session_id, INPUT_HOLD_SUFFIX)
            }
            Self::Receipt {
                session_id,
                request_id,
                text,
                submit,
                if_idle,
            } => {
                let mut path = terminal_path(session_id, INPUT_RECEIPT_SUFFIX)?;
                path.push_str("?seq=1&clientId=");
                encode_component(&mut path, request_id);
                path.push_str("&fingerprint=");
                let units: Vec<_> = wire_text(text, *submit).encode_utf16().collect();
                path.push_str(&input_fingerprint(
                    &units,
                    None,
                    Some(*submit),
                    *if_idle,
                    false,
                ));
                Ok(path)
            }
        }
    }

    fn body(&self) -> Option<String> {
        let value = match *self {
            Self::Shell { .. } => json!({}),
            Self::Reconcile { observation, .. } => json!(ProviderReconcileRequest {
                observation: observation.into(),
            }),
            Self::Resize { cols, rows, .. } => json!(ResizeRequest {
                cols,
                rows,
                viewport_type: ResizeViewport::Unspecified,
                force: false,
            }),
            Self::Send {
                ref text,
                ref request_id,
                submit,
                if_idle,
                ref wait,
                timeout_ms,
                ..
            } => send_body(
                text,
                request_id.as_deref(),
                submit,
                if_idle,
                wait,
                timeout_ms,
            ),
            Self::ReleaseInput {
                ref operation_id, ..
            } => json!(ReleaseTerminalInput {
                operation_id: operation_id.clone(),
            }),
            _ => return None,
        };
        Some(value.to_string())
    }

    fn prepare(&mut self) -> Result<()> {
        if let Self::WaitOutput { r#match, .. } = self
            && !(1..=MAX_OUTPUT_MATCH_UNITS).contains(&r#match.encode_utf16().count())
        {
            return Err((
                "invalid_match",
                "Use a literal match between 1 and 200 UTF-16 units",
            ));
        }
        if let Self::ReleaseInput { operation_id, .. } = self
            && !valid_input_operation_id(operation_id)
        {
            return Err((
                "invalid_input_operation",
                "Use the operation ID from terminal input-hold",
            ));
        }
        if let Self::Send {
            request_id: slot @ None,
            ..
        } = self
        {
            let mut bytes = [0; 16];
            getrandom::getrandom(&mut bytes).map_err(|_| {
                (
                    "entropy_unavailable",
                    "Could not create a terminal input request ID",
                )
            })?;
            *slot = Some(
                uuid::Builder::from_random_bytes(bytes)
                    .into_uuid()
                    .to_string(),
            );
        }
        let (id, text, submit) = match self {
            Self::Send {
                request_id: Some(request_id),
                text,
                submit,
                ..
            } => (request_id, text, submit),
            Self::Receipt {
                request_id,
                text,
                submit,
                ..
            } => (request_id, text, submit),
            _ => return Ok(()),
        };
        if !valid_input_tag(id, 1)
            || text.is_empty()
            || text.encode_utf16().count() + usize::from(*submit) > MAX_INPUT_UNITS
        {
            return Err((
                "invalid_terminal_input",
                "Use a printable request ID and nonempty terminal text within the input limit",
            ));
        }
        Ok(())
    }
}

fn wire_text(text: &str, submit: bool) -> Cow<'_, str> {
    if submit {
        Cow::Owned(format!("{text}\r"))
    } else {
        Cow::Borrowed(text)
    }
}

fn terminal_path(id: &str, suffix: &str) -> Result<String> {
    const BAD_ID: Failure = (
        "invalid_session",
        "Use the full session ID from reverie office terminal list",
    );
    if id.is_empty() || id.contains(['/', '\\']) || id.chars().any(char::is_control) {
        return Err(BAD_ID);
    }
    let mut path = String::from(SESSION_PREFIX);
    encode_component(&mut path, id);
    if path.len() - SESSION_PREFIX.len() > 512 {
        return Err(BAD_ID);
    }
    path.push_str(suffix);
    Ok(path)
}

pub(super) fn entry(
    mut action: Action,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
    watch: Option<WatchRequest>,
) -> ExitCode {
    if !human || !origin.on_host() {
        return chat_failure(json, super::HUMAN.0, super::HUMAN.1, 3);
    }
    let path = match action.prepare().and_then(|()| action.path()) {
        Ok(path) => path,
        Err((code, message)) => return chat_failure(json, code, message, 2),
    };
    let (base, Credentials { headers, .. }) = match connection(human, origin) {
        Ok(connection) => connection,
        Err((code, message)) => return chat_failure(json, code, message, 3),
    };
    let body = action.body();
    let headers = match request_headers(&action, &base, body.as_deref(), headers) {
        Ok(headers) => headers,
        Err((code, message)) => return chat_failure(json, code, message, 2),
    };
    let input = OfficeRequest {
        method: if body.is_some() {
            RequestMethod::Post
        } else {
            RequestMethod::Get
        },
        url: &format!("{base}{path}"),
        headers: &headers,
        body: body.as_deref(),
    };
    if matches!(action, Action::Watch { .. }) {
        return events::watch(json, input, watch);
    }
    if let Action::Send {
        request_id: Some(id),
        ..
    } = &action
    {
        let _ = writeln!(io::stderr().lock(), "Terminal input request {id}");
    }
    report(action, json, input, request)
}

fn request_headers(
    action: &Action,
    base: &str,
    body: Option<&str>,
    mut headers: Vec<(&'static str, String)>,
) -> Result<Vec<(&'static str, String)>> {
    if body.is_some() {
        headers.push(("Origin", request_origin(base)?));
    }
    if matches!(action, Action::Send { .. }) {
        headers.push((INPUT_PROTOCOL_HEADER, INPUT_PROTOCOL_VERSION.to_owned()));
    }
    Ok(headers)
}

fn report(
    action: Action,
    as_json: bool,
    input: OfficeRequest<'_>,
    mut request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> ExitCode {
    let sending = matches!(&action, Action::Send { .. });
    let raw = match request(input) {
        Ok(raw) => raw,
        Err(error) if sending => return send_refusal(as_json, error),
        Err(error) => return refusal(as_json, error),
    };
    if matches!(action, Action::WaitOutput { .. }) {
        return output_wait_report(&raw, as_json);
    }
    if matches!(action, Action::Wait { .. })
        || matches!(&action, Action::Send { wait, .. } if !wait.is_empty())
    {
        return signal_wait_report(&raw, as_json);
    }
    let text = match action {
        Action::List => list(&raw, as_json),
        Action::Shell { recover: true, .. } => shell_recovery_report(&raw, as_json),
        Action::Shell { .. } => shell_report(&raw, as_json),
        Action::Status { .. } | Action::Reconcile { .. } => status(&raw, as_json),
        Action::Show { .. } => snapshot(&raw, as_json),
        Action::Resize { .. } => resize_report(&raw, as_json),
        Action::Send { .. } | Action::Receipt { .. } => input_report(&raw, as_json, sending),
        Action::InputHold { .. } | Action::ReleaseInput { .. } => input_hold(&raw, as_json),
        Action::Watch { .. } => unreachable!("live output uses the stream reader"),
        Action::WaitOutput { .. } | Action::Wait { .. } => {
            unreachable!("waits report a separate exit status")
        }
    };
    match text {
        Ok(text) => match writeln!(io::stdout().lock(), "{text}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(4),
        },
        Err((code, message)) => chat_failure(as_json, code, message, 4),
    }
}

fn shell_report(raw: &str, as_json: bool) -> Result<String> {
    let reply: serde_json::Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    if reply.as_object().is_some_and(|map| map.is_empty())
        || reply.get("success").and_then(serde_json::Value::as_bool) == Some(true)
    {
        return Ok(if as_json {
            raw.into()
        } else {
            "Shell ready.".into()
        });
    }
    Err(INVALID)
}

fn shell_recovery_report(raw: &str, as_json: bool) -> Result<String> {
    #[derive(Deserialize)]
    struct Report {
        state: ShellRecovery,
    }
    let data = response_data(raw)?;
    let report: Report = serde_json::from_str(data.get()).map_err(|_| INVALID)?;
    if as_json {
        return Ok(raw.into());
    }
    Ok(match report.state {
        ShellRecovery::Recovered => "Recovered the existing shell.",
        ShellRecovery::AlreadyRegistered => "The shell is already registered.",
    }
    .into())
}

fn output_wait_report(raw: &str, as_json: bool) -> ExitCode {
    let result = response_data(raw).and_then(|data| {
        serde_json::from_str::<TerminalOutputWait>(data.get()).map_err(|_| INVALID)
    });
    let Ok(result) = result else {
        return chat_failure(
            as_json,
            "invalid_response",
            "Office returned an invalid output wait",
            4,
        );
    };
    let wait = result.wait;
    let text = if as_json {
        raw.to_owned()
    } else if wait.matched {
        wait.snippet
            .filter(|snippet| !snippet.is_empty())
            .unwrap_or_else(|| "Terminal output matched.".into())
    } else if wait.timed_out {
        format!("No match within {} ms.", wait.timeout_ms)
    } else {
        "The pane closed or changed before a match.".into()
    };
    if let Err(error) = writeln!(io::stdout().lock(), "{text}")
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        return ExitCode::from(4);
    }
    ExitCode::from(if wait.matched { 0 } else { 4 })
}

#[derive(Deserialize)]
struct SignalWaitReply {
    wait: TerminalSignalWaitResult,
    #[serde(default)]
    duplicate: bool,
}

fn send_body(
    text: &str,
    request_id: Option<&str>,
    submit: bool,
    if_idle: bool,
    wait: &[WaitFor],
    timeout_ms: Option<u32>,
) -> serde_json::Value {
    let mut body = json!({
        "input":wire_text(text, submit), "clientId":request_id, "seq":1, "useMux":submit
    });
    if if_idle {
        body["ifIdle"] = json!(true);
    }
    if !wait.is_empty() {
        body["wait"] = json!(wait.iter().map(|signal| signal.label()).collect::<Vec<_>>());
    }
    if let Some(timeout_ms) = timeout_ms {
        body["waitTimeout"] = json!(timeout_ms);
    }
    body
}

fn signal_wait_report(raw: &str, as_json: bool) -> ExitCode {
    let result = response_data(raw)
        .and_then(|data| serde_json::from_str::<SignalWaitReply>(data.get()).map_err(|_| INVALID));
    let Ok(result) = result else {
        return chat_failure(
            as_json,
            "invalid_response",
            "Office returned an invalid provider wait",
            4,
        );
    };
    let wait = result.wait;
    let text = if as_json {
        raw.to_owned()
    } else if let Some(signal) = &wait.signal {
        format!("Provider reported {signal}.")
    } else if result.duplicate {
        "The original prompt was already submitted.".to_owned()
    } else if wait.timed_out {
        format!("No provider report within {} ms.", wait.timeout_ms)
    } else {
        "The pane or provider changed during the wait.".to_owned()
    };
    if let Err(error) = writeln!(io::stdout().lock(), "{text}")
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        return ExitCode::from(4);
    }
    ExitCode::from(if wait.signal.is_some() { 0 } else { 4 })
}

fn input_hold(raw: &str, as_json: bool) -> Result<String> {
    let hold: TerminalInputHold =
        serde_json::from_str(response_data(raw)?.get()).map_err(|_| INVALID)?;
    if as_json {
        return Ok(raw.to_owned());
    }
    Ok(match hold.state {
        InputHoldState::Clear => "No uncertain terminal input is held.".into(),
        InputHoldState::InFlight => "Terminal input is still in progress.".into(),
        InputHoldState::Held => match hold.operation_id {
            Some(id) => format!(
                "An earlier input delivery is uncertain. Inspect the pane before releasing operation {id}."
            ),
            None => "An earlier input delivery is held without a recoverable operation ID.".into(),
        },
        InputHoldState::Released => {
            "Input hold released. The earlier delivery remains unconfirmed.".into()
        }
    })
}

fn input_report(raw: &str, as_json: bool, sending: bool) -> Result<String> {
    let mut parsed: serde_json::Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    if sending && parsed.as_object().is_some_and(serde_json::Map::is_empty) {
        // The paired input route can acknowledge the request before exposing its receipt.
        parsed = json!({"success": true, "data": {"state": "unconfirmed"}});
    }
    if parsed["success"] != true {
        return Err((
            "terminal_input_refused",
            "Office refused the terminal input request",
        ));
    }
    if as_json {
        return Ok(parsed.to_string());
    }
    let receipt = parsed["data"].get("receipt").unwrap_or(&parsed["data"]);
    match receipt["state"].as_str() {
        Some("confirmed") => Ok("Terminal input confirmed.".into()),
        Some("held") => Ok("Terminal input held. Check the pane before sending more input.".into()),
        Some("unknown") => Ok("No receipt found for this request.".into()),
        Some("pending") => Ok("Office is still verifying the original input.".into()),
        _ if parsed["data"]["pending"] == true => Ok(
            "Office is verifying submission. Use terminal receipt with the printed request ID, original text and --submit.".into(),
        ),
        _ => Ok("Office accepted the input request. Check its receipt for delivery.".into()),
    }
}

fn send_refusal(json: bool, error: ReadError) -> ExitCode {
    match error {
        ReadError::Api(409, message) => chat_failure(json, "terminal_input_conflict", &message, 4),
        ReadError::Unavailable => chat_failure(
            json,
            "terminal_input_unconfirmed",
            "Check the printed request ID with terminal receipt before repeating the input",
            4,
        ),
        error => refusal(json, error),
    }
}

fn refusal(json: bool, error: ReadError) -> ExitCode {
    let (code, message, status) = match error.without_message() {
        ReadError::Status(401 | 403) => ("refused", "Office refused this owner session", 3),
        ReadError::Status(404) => (
            "terminal_missing",
            "Terminal or endpoint unavailable. Check terminal list and the Office version",
            4,
        ),
        ReadError::Status(409) => (
            "terminal_changed",
            "The Office could not confirm this pane. Refresh terminal list",
            4,
        ),
        _ => (
            "unavailable",
            "Terminal request failed. Check the Office connection and pane state",
            4,
        ),
    };
    chat_failure(json, code, message, status)
}

fn resize_report(raw: &str, as_json: bool) -> Result<String> {
    let size: ResizeResponse = serde_json::from_str(raw).map_err(|_| {
        (
            "terminal_missing",
            "The Office could not report this terminal's size",
        )
    })?;
    if as_json {
        Ok(json!(size).to_string())
    } else {
        Ok(format!("{} columns × {} rows", size.cols, size.rows))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inventory {
    sessions: Vec<Row>,
    mux_available: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    session_id: String,
    name: Option<String>,
    remote: Option<IgnoredAny>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Terminal {
    session_id: String,
    name: Option<String>,
    remote: bool,
}

fn list(raw: &str, as_json: bool) -> Result<String> {
    let inventory = inventory_response(raw)?;
    let terminals = inventory.sessions.into_iter().map(|row| Terminal {
        session_id: row.session_id,
        name: row.name,
        remote: row.remote.is_some(),
    });
    if as_json {
        return Ok(json!({"version":1,"success":true,"data":{
            "muxAvailable":inventory.mux_available,"sessions":terminals.collect::<Vec<_>>()
        }})
        .to_string());
    }
    let lines = terminals
        .map(|row| {
            let label = row.name.as_deref().unwrap_or("Unnamed terminal");
            let location = if row.remote { " (remote)" } else { "" };
            format!("{label:?}  {:?}{location}", row.session_id)
        })
        .collect::<Vec<_>>();
    if lines.is_empty() {
        return Ok("No terminal sessions.".into());
    }
    Ok(lines.join("\n"))
}

// The standalone front serves a bare inventory; the paired Office front uses
// the shared success envelope. Classify the wire shape before decoding so a
// failed or ambiguous envelope cannot fall back to a bare successful inventory.
fn inventory_response(raw: &str) -> Result<Inventory> {
    let js_json::Value::Object(fields) = js_json::parse_unique(raw, 128).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let enveloped = fields.get("success").is_some() || fields.get("data").is_some();
    let data = if enveloped {
        if fields.get("sessions").is_some() || fields.get("muxAvailable").is_some() {
            return Err(INVALID);
        }
        response_data(raw)?.get()
    } else {
        raw
    };
    serde_json::from_str(data).map_err(|_| INVALID)
}

fn response_data(raw: &str) -> Result<&RawValue> {
    #[derive(Deserialize)]
    struct Reply<'a> {
        success: bool,
        #[serde(borrow)]
        data: &'a RawValue,
    }
    let Reply {
        success: true,
        data,
    } = serde_json::from_str(raw).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    Ok(data)
}

fn versioned(data: &RawValue) -> String {
    format!(r#"{{"version":1,"success":true,"data":{data}}}"#)
}

fn snapshot(raw: &str, as_json: bool) -> Result<String> {
    let data = response_data(raw)?;
    if as_json {
        return Ok(versioned(data));
    }
    let js_json::Value::Object(snapshot) = js_json::parse(data.get(), 5).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let Some(js_json::Value::String(output)) = snapshot.get("terminalBuffer") else {
        return Err(INVALID);
    };
    Ok(PlainText::default()
        .read(&String::from_utf16_lossy(output))
        .trim_end_matches('\n')
        .to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HoldStatus {
    session_id: Option<String>,
    status_source: Option<String>,
    launch_held: bool,
    input_held: bool,
    hold_kind: Option<String>,
    owner_stop_pending: Option<bool>,
    terminal_input_held: Option<bool>,
    last_reconciliation: Option<LastCheck>,
    shell_recovery: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct LastCheck {
    outcome: String,
    reason: Option<String>,
}

fn status(raw: &str, as_json: bool) -> Result<String> {
    let data = response_data(raw)?;
    let status: HoldStatus = serde_json::from_str(data.get()).map_err(|_| INVALID)?;
    if as_json {
        return Ok(versioned(data));
    }
    let heading = match status.status_source.as_deref() {
        Some("saved") => "Saved recovery state",
        Some("live") => "Live recovery state",
        _ => "Recovery state",
    };
    let kind = status
        .hold_kind
        .as_deref()
        .and_then(ProviderHoldKind::from_name);
    let launch = match (status.launch_held, kind) {
        (true, Some(ProviderHoldKind::LoadedIntent)) => "held (unsettled launch history)",
        (true, Some(ProviderHoldKind::Intrinsic)) => "held (unconfirmed provider dispatch)",
        (true, None) => "held",
        (false, _) => "no hold reported",
    };
    let stop = hold_label(status.owner_stop_pending, "pending");
    let terminal = hold_label(status.terminal_input_held, "unconfirmed");
    let provider = hold_label(Some(status.input_held), "held");
    let mut text = format!(
        "{heading}\nProvider launch  {launch}\nProvider input   {provider}\nOwner stop       {stop}\nTerminal input   {terminal}"
    );
    if let Some(last) = status.last_reconciliation {
        let _ = write!(text, "\nLast check       {:?}", last.outcome);
        if let Some(reason) = last.reason {
            let _ = write!(text, " ({reason:?})");
        }
    }
    if status.shell_recovery.is_some() {
        let id = status
            .session_id
            .as_deref()
            .filter(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
            .unwrap_or("SESSION_ID");
        let _ = write!(
            text,
            "\nShell recovery   reverie terminal shell {id} --recover"
        );
    }
    Ok(text)
}

fn hold_label(value: Option<bool>, held: &'static str) -> &'static str {
    match value {
        Some(true) => held,
        Some(false) => "no hold reported",
        None => "status unavailable",
    }
}

#[derive(Default)]
struct PlainText {
    parser: Parser,
    printed: Printed,
}

impl PlainText {
    fn read(&mut self, input: &str) -> &str {
        self.printed.0.clear();
        for byte in input.bytes() {
            self.parser.advance(&mut self.printed, byte);
        }
        &self.printed.0
    }
}

#[derive(Default)]
struct Printed(String);

impl Perform for Printed {
    fn print(&mut self, c: char) {
        if !c.is_control() {
            self.0.push(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        if matches!(byte, b'\n' | b'\t') {
            self.0.push(char::from(byte));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn owner_send_preserves_authentication_and_declares_receipt_aware_input() {
        let action = Action::Send {
            session_id: "terminal".into(),
            text: "fixture text".into(),
            submit: false,
            if_idle: false,
            wait: Vec::new(),
            timeout_ms: None,
            request_id: Some("fixture-request".into()),
        };
        let body = action.body().unwrap();
        let headers = request_headers(
            &action,
            "http://127.0.0.1:3000/office",
            Some(&body),
            vec![("Cookie", "fixture-cookie".into())],
        )
        .unwrap();
        assert!(
            headers
                .iter()
                .any(|(key, value)| *key == "Cookie" && value == "fixture-cookie")
        );
        assert!(
            headers
                .iter()
                .any(|(key, value)| *key == "Origin" && value == "http://127.0.0.1:3000")
        );
        assert!(
            headers
                .iter()
                .any(|(key, value)| *key == "x-reverie-input-protocol" && value == "2")
        );
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["clientId"], "fixture-request");
        assert_eq!(body["seq"], 1);
        assert_eq!(body["input"], "fixture text");
    }

    #[test]
    fn a_bare_send_acknowledgment_does_not_claim_delivery() {
        let report = input_report("{}", true, true).unwrap();
        let value: Value = serde_json::from_str(&report).unwrap();
        assert_eq!(
            value,
            json!({"success":true,"data":{"state":"unconfirmed"}})
        );
        assert!(
            input_report("{}", false, true)
                .unwrap()
                .contains("Check its receipt")
        );
        assert!(input_report("{}", true, false).is_err());
    }

    #[test]
    fn recovery_explains_holds_and_indicates_saved_evidence() {
        let raw = r#"{"success":true,"data":{"statusSource":"saved","launchHeld":true,"holdKind":"loaded-intent","inputHeld":true,"ownerStopPending":true,"terminalInputHeld":false}}"#;
        let text = status(raw, false).unwrap();
        assert!(text.starts_with("Saved recovery state"));
        assert!(text.contains("held (unsettled launch history)"));
        assert!(text.contains("Owner stop       pending"));
        assert_eq!(
            serde_json::from_str::<Value>(&status(raw, true).unwrap()).unwrap()["version"],
            1
        );
    }

    #[test]
    fn snapshot_handles_legacy_surrogates_and_strips_terminal_controls() {
        let response =
            r#"{"success":true,"data":{"terminalBuffer":"one\r\n\u001b[32mnext\u001b[0m\udc00"}}"#;
        assert_eq!(snapshot(response, false).unwrap(), "one\nnext�");
        assert!(snapshot(response, true).unwrap().contains("\\udc00"));
        let mut text = PlainText::default();
        assert_eq!(text.read("a\x1b]52;"), "a");
        assert_eq!(text.read("payload\x07z\x1b[6n"), "z");
    }

    #[test]
    fn list_exposes_only_selection_fields_and_does_not_execute_labels() {
        let raw = r#"{"muxAvailable":true,"sessions":[{"sessionId":"abc","name":"\u001b[x","workingDir":"/private"}]}"#;
        let result: Value = serde_json::from_str(&list(raw, true).unwrap()).unwrap();
        assert_eq!(
            result["data"]["sessions"],
            json!([{"sessionId":"abc","name":"\u{1b}[x","remote":false}])
        );
        assert!(!list(raw, false).unwrap().contains('\x1b'));
    }

    #[test]
    fn list_accepts_standalone_and_paired_inventory_responses() {
        let bare = r#"{"sessions":[{"sessionId":"local","name":"Shell"},{"sessionId":"remote","remote":{}}],"muxAvailable":true}"#;
        let paired = format!(r#"{{"success":true,"data":{bare}}}"#);
        for as_json in [false, true] {
            assert_eq!(
                list(bare, as_json).unwrap(),
                list(&paired, as_json).unwrap()
            );
        }
        let result: Value = serde_json::from_str(&list(&paired, true).unwrap()).unwrap();
        assert_eq!(result["version"], 1);
        assert_eq!(result["data"]["sessions"][1]["remote"], true);
    }

    #[test]
    fn list_rejects_failed_malformed_and_ambiguous_inventory_responses() {
        for raw in [
            r#"{"success":false,"data":{"sessions":[],"muxAvailable":true}}"#,
            r#"{"success":true,"data":null}"#,
            r#"{"success":true,"data":{"sessions":[]}}"#,
            r#"{"data":{"sessions":[],"muxAvailable":true}}"#,
            r#"{"success":true,"data":{"sessions":[],"muxAvailable":true},"sessions":[]}"#,
            r#"{"success":false,"sessions":[],"muxAvailable":true}"#,
            r#"{"sessions":[],"sessions":[],"muxAvailable":true}"#,
            r#"{"success":false,"success":true,"data":{"sessions":[],"muxAvailable":true}}"#,
            r#"{"success":true,"data":{"sessions":[],"muxAvailable":true,"muxAvailable":false}}"#,
            r#"[]"#,
        ] {
            assert!(list(raw, true).is_err(), "accepted {raw}");
        }
    }
}
