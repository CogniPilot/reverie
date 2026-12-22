use super::{
    AUTH, INVALID, OfficeRequest, Origin, ReadError, RequestMethod, Result, base_url, connection,
    human_cookie, request_origin,
};
use clap::Subcommand;
use reverie_contracts::{
    plan_install_receipt::account_login::{
        ACCOUNTS_PATH, BATCH_PATH, BATCH_REQUEST_SECONDS, LOGINS_PATH, REQUEST_SECONDS,
        authorization_code,
    },
    plan_move_status::valid_id,
};
use serde_json::{Map, Value, json};
use std::{
    env,
    io::{self, IsTerminal, Read},
};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Start provider sign-in using an ID from the subscription profile list.
    Start { account: String },
    /// Start sign-in for every account that needs it.
    StartAll,
    /// Read the browser link, device code or outcome for a sign-in.
    Status { login: String },
    /// Submit a Claude code. After login, pipe the code. With --session-stdin, pipe
    /// the owner session on line one and the code on line two.
    Code { login: String },
    /// Close the provider sign-in session.
    Cancel { login: String },
}

const CODE_INPUT: (&str, &str) = (
    "invalid_code",
    "Pipe a fresh Claude code, after the owner session on its own line with --session-stdin",
);

pub(super) fn server_timeout(method: RequestMethod, path: &str) -> Option<u64> {
    match method {
        RequestMethod::Post if path == BATCH_PATH => Some(BATCH_REQUEST_SECONDS),
        RequestMethod::Post => (path.starts_with(ACCOUNTS_PATH) && path.ends_with("/login")
            || path.starts_with(LOGINS_PATH) && path.ends_with("/code"))
        .then_some(REQUEST_SECONDS),
        RequestMethod::Delete => path.starts_with(LOGINS_PATH).then_some(REQUEST_SECONDS),
        _ => None,
    }
}

pub(super) fn run(
    action: &Action,
    human: bool,
    origin: Origin<'_>,
    mut request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> Result<(String, String)> {
    if !human {
        return Err(super::HUMAN);
    }
    let (method, path) = target(action)?;
    let (base, mut headers, body) = if matches!(action, Action::Code { .. }) {
        let (base, cookie, code) = code_credentials(origin)?;
        (
            base,
            vec![("Cookie", cookie)],
            Some(json!({ "code": code }).to_string()),
        )
    } else {
        let (base, credentials) = connection(human, origin)?;
        (base, credentials.headers, None)
    };
    if method != RequestMethod::Get {
        headers.push(("Origin", request_origin(&base)?));
    }
    if body.is_some() {
        headers.push(("Content-Type", "application/json".into()));
    }
    let raw = request(OfficeRequest {
        method,
        url: &format!("{base}{path}"),
        headers: &headers,
        body: body.as_deref(),
    })
    .map_err(refusal)?;
    report(&raw, matches!(action, Action::StartAll))
}

fn target(action: &Action) -> Result<(RequestMethod, String)> {
    let (id, method, prefix, suffix) = match action {
        Action::Start { account } => (account, RequestMethod::Post, ACCOUNTS_PATH, "/login"),
        Action::StartAll => return Ok((RequestMethod::Post, BATCH_PATH.to_owned())),
        Action::Status { login } => (login, RequestMethod::Get, LOGINS_PATH, ""),
        Action::Code { login } => (login, RequestMethod::Post, LOGINS_PATH, "/code"),
        Action::Cancel { login } => (login, RequestMethod::Delete, LOGINS_PATH, ""),
    };
    if !valid_id(id) {
        return Err(("invalid_id", "Use the exact account ID or sign-in ID"));
    }
    Ok((method, format!("{prefix}{id}{suffix}")))
}

fn code_credentials(origin: Origin<'_>) -> Result<(String, String, String)> {
    if !origin.on_host() || io::stdin().is_terminal() || crate::sign_in::laptop_selected() {
        return Err(AUTH);
    }
    let configured = env::var("REVERIE_API_URL").unwrap_or_default();
    let base = base_url(&configured, false)?.to_owned();
    let saved = match origin {
        Origin::HostSession(cookie) => Some(cookie),
        _ => None,
    };
    let (cookie, code) = code_input(io::stdin().lock(), saved)?;
    Ok((base, cookie, code))
}

/// A piped session comes first on its own line. After `login` only the code is piped.
fn code_input(input: impl Read, saved: Option<&str>) -> Result<(String, String)> {
    const LIMIT: usize = 1_200;
    let mut raw = String::new();
    input
        .take(LIMIT as u64)
        .read_to_string(&mut raw)
        .map_err(|_| CODE_INPUT)?;
    if raw.len() == LIMIT {
        return Err(CODE_INPUT);
    }
    let (cookie, input) = match saved {
        Some(cookie) => (cookie.to_owned(), raw.as_str()),
        None => {
            let (session, input) = raw.split_once('\n').ok_or(CODE_INPUT)?;
            (human_cookie(session.as_bytes())?, input)
        }
    };
    let code = authorization_code(input).ok_or(CODE_INPUT)?;
    Ok((cookie, code.to_owned()))
}

fn refusal(error: ReadError) -> (&'static str, &'static str) {
    match error.without_message() {
        ReadError::Status(400) => ("invalid_code", "The Office rejected the sign-in code"),
        ReadError::Status(401 | 403) => AUTH,
        ReadError::Status(404) => ("missing", "No such account or sign-in"),
        ReadError::Status(409) => ("conflict", "Check the current state of the sign-in"),
        _ => (
            "unavailable",
            "Check that the Office and provider CLI are available",
        ),
    }
}

fn report(raw: &str, batch: bool) -> Result<(String, String)> {
    let mut reply: Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    if reply["success"] != true {
        return Err(INVALID);
    }
    let data = reply["data"].as_object_mut().ok_or(INVALID)?;
    let text = if batch {
        batch_report(data)?
    } else {
        render(data)?
    };
    Ok((serde_json::to_string(data).map_err(|_| INVALID)?, text))
}

fn batch_report(data: &mut Map<String, Value>) -> Result<String> {
    let logins = data
        .get_mut("logins")
        .and_then(Value::as_array_mut)
        .ok_or(INVALID)?;
    let mut lines = logins
        .iter_mut()
        .map(|login| render(login.as_object_mut().ok_or(INVALID)?))
        .collect::<Result<Vec<_>>>()?;
    for error in data
        .get("errors")
        .and_then(Value::as_array)
        .ok_or(INVALID)?
    {
        let label = error["label"].as_str().ok_or(INVALID)?;
        let reason = error["error"].as_str().ok_or(INVALID)?;
        lines.push(format!("{label:?} · {reason:?}"));
    }
    if lines.is_empty() {
        lines.push("All accounts are signed in".into());
    }
    Ok(lines.join("\n\n"))
}

fn render(view: &mut Map<String, Value>) -> Result<String> {
    view.remove("qrSvg");
    let item = |key| view.get(key).and_then(Value::as_str).ok_or(INVALID);
    let id = item("id")?;
    if !valid_id(id) {
        return Err(INVALID);
    }
    let mut output = vec![
        format!("{id} · {:?}", item("state")?),
        format!("{:?}", item("message")?),
    ];
    if let Ok(link) = item("url") {
        output.push(format!("Open {link:?}"));
    }
    if let Ok(code) = item("code") {
        output.push(format!("Device code {code:?}"));
    }
    if view.get("needsCode") == Some(&Value::Bool(true)) {
        output.push(format!(
            "Submit the code with reverie office plans login code {id}"
        ));
    }
    Ok(output.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_only_accepts_literal_codes_and_preserves_id_and_origin_paths() {
        let token = "x".repeat(43);
        let input = format!("{token}\nAbC123#xyz\n");
        let (cookie, code) = code_input(input.as_bytes(), None).unwrap();
        assert_eq!(cookie, format!("reverie_owner={token}"));
        assert_eq!(code, "AbC123#xyz");
        assert!(code_input(format!("{token}\nAbC123\nxyz").as_bytes(), None).is_err());
        let (saved, code) = code_input("AbC123#xyz\n".as_bytes(), Some(&cookie)).unwrap();
        assert_eq!((saved, code.as_str()), (cookie.clone(), "AbC123#xyz"));
        assert!(code_input(input.as_bytes(), Some(&cookie)).is_err());
        assert_eq!(
            target(&Action::Cancel {
                login: "abc".into()
            })
            .unwrap(),
            (RequestMethod::Delete, "/api/plans/logins/abc".into())
        );
    }
}
