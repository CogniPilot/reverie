use super::{
    INVALID, OfficeRequest, Origin, ReadError, RequestMethod, Result, connection, request_origin,
};
use clap::Subcommand;
use reverie_contracts::{
    js_json::{self, Object, Value},
    plan_move_status::{
        ABANDON_SUFFIX, AbandonInput, PREFIX, PREVIEW, PreviewInput, RECENT, SUFFIX, valid_id,
    },
};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Subcommand)]
pub(super) enum Action {
    /// Inspect one move by the full ID from the recent moves list.
    Status { id: String },
    /// Verify the employee's current plan and see whether their session is working.
    Preview {
        /// Employee ID from the roster.
        #[arg(long)]
        employee: String,
        /// Current session ID for that employee.
        #[arg(long)]
        session: String,
        /// Also verify sign-in for this destination plan ID.
        #[arg(long)]
        to_account: Option<String>,
    },
    /// Close a held move so its laptop can be rebuilt.
    Abandon {
        /// Full move ID from the recent moves list.
        id: String,
        /// Employee ID shown in the move details.
        #[arg(long)]
        employee: String,
    },
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    data: Box<RawValue>,
}

pub(super) fn run(
    action: Option<&Action>,
    human: bool,
    origin: Origin<'_>,
    mut request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> Result<(String, String)> {
    if !human {
        return Err(super::HUMAN);
    }
    let path = path(action)?;
    let body = body(action)?;
    let preview = matches!(action, Some(Action::Preview { .. }));
    let (base, mut credentials) = connection(human, origin)?;
    credentials.headers.push(("Origin", request_origin(&base)?));
    credentials
        .headers
        .push(("Content-Type", "application/json".into()));
    let text = request(OfficeRequest {
        method: RequestMethod::Post,
        url: &format!("{base}{path}"),
        headers: &credentials.headers,
        body: Some(&body),
    })
    .map_err(|error| match error.without_message() {
        ReadError::Status(401 | 403) => ("refused", "Office refused this identity or action"),
        ReadError::Status(422) if preview => (
            "destination_unconfirmed",
            "The Office could not confirm sign-in for the selected destination plan",
        ),
        ReadError::Status(404 | 409) if preview => (
            "source_unconfirmed",
            "The Office could not verify this employee and session for a move",
        ),
        _ if preview => ("unavailable", "Plan move preview is unavailable"),
        ReadError::Status(404) => (
            "move_missing",
            "No matching plan move is visible to this session",
        ),
        ReadError::Status(409) => (
            "move_held",
            "The move is still held. Inspect its status before retrying.",
        ),
        _ => ("unavailable", "Plan move status is unavailable"),
    })?;
    report(action, &text)
}

fn path(action: Option<&Action>) -> Result<String> {
    match action {
        None => Ok(RECENT.into()),
        Some(Action::Preview { .. }) => Ok(PREVIEW.into()),
        Some(Action::Status { id }) if valid_id(id) => Ok(format!("{PREFIX}{id}{SUFFIX}")),
        Some(Action::Abandon { id, .. }) if valid_id(id) => {
            Ok(format!("{PREFIX}{id}{ABANDON_SUFFIX}"))
        }
        Some(_) => Err((
            "invalid_move_id",
            "Use a full plan move ID from the recent moves list",
        )),
    }
}

fn body(action: Option<&Action>) -> Result<String> {
    match action {
        Some(Action::Preview {
            employee,
            session,
            to_account,
        }) => preview_body(employee, session, to_account.as_deref()),
        Some(Action::Abandon { employee, .. }) if valid_id(employee) => {
            serde_json::to_string(&AbandonInput {
                employee_id: employee.clone(),
            })
            .map_err(|_| INVALID)
        }
        Some(Action::Abandon { .. }) => Err((
            "invalid_employee_id",
            "Use a full employee ID from the move details",
        )),
        _ => Ok("{}".to_owned()),
    }
}

fn preview_body(employee: &str, session: &str, to_account: Option<&str>) -> Result<String> {
    if !valid_id(employee) || !valid_id(session) {
        return Err((
            "invalid_move_source",
            "Use the full employee ID and current session ID from the roster",
        ));
    }
    if to_account.is_some_and(|id| !valid_id(id)) {
        return Err((
            "invalid_destination_plan",
            "Use the destination account ID from Plans",
        ));
    }
    serde_json::to_string(&PreviewInput {
        employee_id: employee.to_owned(),
        session_id: session.to_owned(),
        to_account: to_account.map(str::to_owned),
    })
    .map_err(|_| INVALID)
}

fn report(action: Option<&Action>, text: &str) -> Result<(String, String)> {
    let response: Envelope = serde_json::from_str(text).map_err(|_| INVALID)?;
    if !response.success {
        return Err(INVALID);
    }
    let text = response.data.get();
    let value = js_json::parse_unique(text, 32).map_err(|_| INVALID)?;
    let rows = match (action, value) {
        (Some(Action::Preview { to_account, .. }), Value::Object(row)) => {
            return Ok((text.to_owned(), preview_line(&row, to_account.as_deref())?));
        }
        (Some(_), row @ Value::Object(_)) => vec![row],
        (None, Value::Array(rows)) => rows,
        _ => return Err(INVALID),
    };
    let lines: Result<Vec<_>> = rows.iter().map(line).collect();
    let lines = lines?;
    let report = if lines.is_empty() {
        "No recent plan moves".to_owned()
    } else {
        lines.join("\n")
    };
    Ok((text.to_owned(), report))
}

fn preview_line(row: &Object, target: Option<&str>) -> Result<String> {
    let employee = field(row, "name")?;
    let session = field(row, "sessionId")?;
    let account = field(row, "account")?;
    let activity = match row.get("working") {
        Some(Value::Bool(true)) => "Working",
        Some(Value::Bool(false)) => "No active work",
        _ => return Err(INVALID),
    };
    let mut summary = format!("{employee:?}  Session {session:?}  Plan {account:?}\n  {activity}");
    if let Some(target) = target {
        let Some(Value::Object(destination)) = row.get("destination") else {
            return Err(INVALID);
        };
        let mode = field(destination, "mode")?;
        if field(destination, "account")? != target || !matches!(mode.as_str(), "claude" | "codex")
        {
            return Err(INVALID);
        }
        summary.push_str(&format!("\n  Destination {target:?} ({mode}) is signed in"));
    }
    Ok(summary)
}

fn line(row: &Value) -> Result<String> {
    let Value::Object(row) = row else {
        return Err(INVALID);
    };
    let id = field(row, "id")?;
    let employee = field(row, "name")?;
    let phase = field(row, "phase")?;
    let from = field(row, "fromAccount")?;
    let to = field(row, "toAccount")?;
    let mut label = format!("{id:?}  {employee:?}  {phase:?}  {from:?} → {to:?}");
    if row.get("error").is_some() {
        let reason = field(row, "error")?;
        label.push_str(&format!("\n  {reason:?}"));
    }
    Ok(label)
}

fn field(row: &Object, name: &str) -> Result<String> {
    let Some(Value::String(text)) = row.get(name) else {
        return Err(INVALID);
    };
    Ok(String::from_utf16_lossy(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn defaults_to_recent_and_checks_the_exact_status_id() {
        assert_eq!(path(None).unwrap(), RECENT);
        let action = Action::Status {
            id: "move-1".into(),
        };
        assert_eq!(
            path(Some(&action)).unwrap(),
            "/api/plans/moves/move-1/status"
        );
        let bad = Action::Status {
            id: "../move".into(),
        };
        assert!(path(Some(&bad)).is_err());
    }

    #[test]
    fn abandonment_validates_both_ids_and_uses_the_same_owner_http_command() {
        let action = Action::Abandon {
            id: "move-1".into(),
            employee: "employee-2".into(),
        };
        assert_eq!(
            path(Some(&action)).unwrap(),
            "/api/plans/moves/move-1/abandon"
        );
        assert_eq!(
            body(Some(&action)).unwrap(),
            r#"{"employeeId":"employee-2"}"#
        );
        let url = format!("http://localhost{}", path(Some(&action)).unwrap());
        let request = OfficeRequest {
            method: RequestMethod::Post,
            url: &url,
            headers: &[],
            body: None,
        };
        assert_eq!(
            request.extended_timeout_seconds(),
            Some(reverie_contracts::plan_move_status::ABANDON_RESPONSE_SECONDS + 5)
        );
        let bad = Action::Abandon {
            id: "move-1".into(),
            employee: "../employee".into(),
        };
        assert!(body(Some(&bad)).is_err());
    }

    #[test]
    fn preview_uses_the_owner_snapshot_route_and_shows_working_state() {
        let args = crate::Args::try_parse_from([
            "reverie",
            "plans",
            "moves",
            "preview",
            "--employee",
            "employee-2",
            "--session",
            "session-1",
            "--session-stdin",
        ])
        .unwrap();
        let crate::Action::Plans {
            command:
                Some(crate::Plans::Moves {
                    command: Some(action),
                }),
        } = args.command
        else {
            panic!("plan move preview command");
        };
        assert!(args.session_stdin);
        assert_eq!(path(Some(&action)).unwrap(), "/api/plans/moves/preview");
        assert_eq!(
            body(Some(&action)).unwrap(),
            r#"{"employeeId":"employee-2","sessionId":"session-1"}"#
        );
        let snapshot =
            r#"{"name":"Casey","sessionId":"session-1","account":"plan-2","working":true}"#;
        let (wire, terminal) = report(
            Some(&action),
            &format!(r#"{{"success":true,"data":{snapshot}}}"#),
        )
        .unwrap();
        assert_eq!(wire, snapshot);
        assert_eq!(
            terminal,
            "\"Casey\"  Session \"session-1\"  Plan \"plan-2\"\n  Working"
        );
        let request = OfficeRequest {
            method: RequestMethod::Post,
            url: "http://localhost/api/plans/moves/preview",
            headers: &[],
            body: None,
        };
        assert_eq!(
            request.extended_timeout_seconds(),
            Some(reverie_contracts::plan_move_status::PREVIEW_RESPONSE_SECONDS + 5)
        );
        let invalid = Action::Preview {
            employee: "employee-2".into(),
            session: "../session".into(),
            to_account: None,
        };
        assert!(body(Some(&invalid)).is_err());
    }

    #[test]
    fn target_preview_requires_a_response_for_the_exact_requested_account() {
        let action = Action::Preview {
            employee: "employee".into(),
            session: "session".into(),
            to_account: Some("plan-3".into()),
        };
        assert_eq!(
            body(Some(&action)).unwrap(),
            r#"{"employeeId":"employee","sessionId":"session","toAccount":"plan-3"}"#
        );
        let base = r#""name":"Casey","sessionId":"session","account":"plan-2","working":false"#;
        let output = |fields| {
            report(
                Some(&action),
                &format!(r#"{{"success":true,"data":{{{base}{fields}}}}}"#),
            )
        };
        assert!(output("").is_err());
        assert!(output(r#","destination":{"account":"plan-2","mode":"claude"}"#).is_err());
        let (_, terminal) =
            output(r#","destination":{"account":"plan-3","mode":"claude"}"#).unwrap();
        assert!(terminal.contains(r#"Destination "plan-3" (claude) is signed in"#));
    }

    #[test]
    fn keeps_wire_strings_and_quotes_terminal_text() {
        let data = r#"[{"id":"move","name":"A\ud800","phase":"recovery-required","fromAccount":"old","toAccount":"new"}]"#;
        let (wire, terminal) =
            report(None, &format!(r#"{{"success":true,"data":{data}}}"#)).unwrap();
        assert_eq!(wire, data);
        assert!(terminal.contains(r#""move"  "A�"  "recovery-required""#));
    }
}
