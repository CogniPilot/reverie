//! Access the Office using the packaged HTTP/TLS client.
use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderValue, Uri};
use reverie_office_cli::{Origin, ReadError, RequestMethod, selected_worker_identity};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    io::{Read, Write},
    process::{Child, Command, ExitCode, Stdio},
};

const SESSIONS: &str = "/api/v1/sessions";
const MAX_RESPONSE: usize = 16 * 1024 * 1024;
const MAX_REDIRECTS: usize = 10;
const CURL: &str = match option_env!("REVERIE_FIXED_BACKEND_CURL") {
    Some(path) => path,
    None => "curl",
};

fn http_uri(url: &str) -> Result<Uri> {
    let uri = url.parse::<Uri>().map_err(|_| "invalid Reverie API URL")?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || !uri.authority().is_some_and(|authority| {
            !authority.host().is_empty() && !authority.as_str().contains('@')
        })
        || url.contains('#')
    {
        return Err("configure a Reverie HTTP API URL without embedded credentials or fragment");
    }
    Ok(uri)
}

fn origin_matches(original: &Uri, next: &Uri) -> bool {
    fn port(uri: &Uri) -> u16 {
        uri.port_u16()
            .unwrap_or(if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            })
    }
    original.scheme() == next.scheme()
        && port(original) == port(next)
        && original
            .host()
            .zip(next.host())
            .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn headers(id: Option<&str>, default_user: &str) -> Result<String> {
    let mut headers = String::from("Content-Type: application/json\n");
    if let Some(id) = id {
        HeaderValue::from_str(id).map_err(|_| "invalid Reverie session identity")?;
        headers.push_str(&format!("X-Reverie-Parent-Session: {id}\n"));
    }
    // A boxed laptop proves itself with its own office credential. The office
    // refuses that credential beside a human password, so it is sent alone.
    if let Some(credential) = selected_worker_identity()? {
        HeaderValue::from_str(&credential).map_err(|_| "invalid Reverie laptop credential")?;
        headers.push_str(&format!("X-Reverie-Worker-Identity: {credential}\n"));
        return Ok(headers);
    }
    if let Ok(password) = env::var("REVERIE_PASSWORD")
        && !password.is_empty()
    {
        let username = env::var("REVERIE_USERNAME").unwrap_or_else(|_| default_user.into());
        let authorization = STANDARD.encode(format!("{username}:{password}"));
        headers.push_str(&format!("Authorization: Basic {authorization}\n"));
    }
    Ok(headers)
}

fn curl(url: &str, timeout: &str, method: RequestMethod, body: bool) -> Result<Child> {
    Command::new(CURL)
        .args([
            "-q",
            "--silent",
            "--globoff",
            "--proto",
            "=http,https",
            "--max-time",
            timeout,
            "--request",
            method.as_str(),
            "--write-out",
            "\\n%{http_code}\\n%{redirect_url}",
            "--url",
            url,
        ])
        .args(if body {
            ["--config", "-"]
        } else {
            ["--header", "@-"]
        })
        .env_remove("REVERIE_PASSWORD")
        .env_remove("SSLKEYLOGFILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "could not start the Reverie API client")
}

fn exchange(child: &mut Child, headers: &str) -> Result<Vec<u8>> {
    child
        .stdin
        .take()
        .ok_or("Reverie API client has no input pipe")?
        .write_all(headers.as_bytes())
        .map_err(|_| "could not send the Reverie API request")?;
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or("Reverie API client has no output pipe")?
        .take(MAX_RESPONSE as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|_| "could not read the Reverie API response")?;
    if output.len() > MAX_RESPONSE {
        return Err("Reverie API response is too large");
    }
    Ok(output)
}

enum Response {
    Data(String),
    Redirect(String),
}

pub(super) enum FetchError {
    Protocol(&'static str),
    Transport,
    Http(u16, String),
}

impl From<&'static str> for FetchError {
    fn from(error: &'static str) -> Self {
        Self::Protocol(error)
    }
}

impl FetchError {
    pub(super) fn message(&self) -> &'static str {
        match self {
            Self::Protocol(message) => message,
            Self::Transport => "Reverie API request failed",
            Self::Http(401 | 403, _) => {
                "Reverie API rejected the session lookup: the office did not accept this session's credentials"
            }
            Self::Http(_, _) => "Reverie API rejected the session lookup",
        }
    }
}

type FetchResult<T> = std::result::Result<T, FetchError>;

fn post_input(headers: &str, body: &str) -> String {
    fn quoted(value: &str) -> String {
        value.replace('\\', "\\\\").replace('"', "\\\"")
    }
    let mut config = String::from("header = \"Content-Type: application/json\"\n");
    for header in headers.lines() {
        config.push_str(&format!("header = \"{}\"\n", quoted(header)));
    }
    config.push_str(&format!("data-binary = \"{}\"\n", quoted(body)));
    config
}

fn request(
    url: &str,
    headers: &str,
    timeout: &str,
    method: RequestMethod,
    body: Option<&str>,
) -> FetchResult<Response> {
    let mut child = curl(url, timeout, method, body.is_some())?;
    let config = body.map(|body| post_input(headers, body));
    let response = exchange(&mut child, config.as_deref().unwrap_or(headers));
    if response.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|_| "Reverie API client did not finish")?;
    let response = response?;
    if !status.success() {
        return Err(FetchError::Transport);
    }
    let response = std::str::from_utf8(&response).map_err(|_| "invalid Reverie API response")?;
    let mut fields = response.rsplitn(3, '\n');
    match (fields.next(), fields.next(), fields.next()) {
        (Some(_), Some(status), Some(body)) if status.starts_with('2') => {
            Ok(Response::Data(body.to_owned()))
        }
        (Some(location), Some("301" | "302" | "303" | "307" | "308"), Some(_))
            if !location.is_empty() =>
        {
            Ok(Response::Redirect(location.to_owned()))
        }
        (Some(_), Some(status), Some(body)) => {
            let code = status.parse().map_err(|_| "invalid Reverie API status")?;
            Err(FetchError::Http(code, body.to_owned()))
        }
        _ => Err("invalid Reverie API response".into()),
    }
}

pub(super) fn client_entry(raw: impl Iterator<Item = OsString>) -> ExitCode {
    reverie_office_cli::entry(raw, Origin::Host, |read| {
        let headers: String = read
            .headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\n"))
            .collect();
        match request(read.url, &headers, "10", read.method, read.body) {
            Ok(Response::Data(value)) => Ok(value),
            Err(FetchError::Http(status, body)) if read.body.is_some() => {
                Err(ReadError::from_response(status, &body))
            }
            Err(FetchError::Http(status, _)) => Err(ReadError::Status(status)),
            _ => Err(ReadError::Unavailable),
        }
    })
}

fn get(base: &str, id: Option<&str>, path: &str, user: &str, timeout: &str) -> FetchResult<Value> {
    let base = base.trim_end_matches('/');
    let origin = http_uri(base)?;
    if origin.query().is_some() {
        return Err("configure a Reverie API base URL without a query".into());
    }
    let mut url = format!("{base}{path}");
    let headers = headers(id, user)?;
    for _ in 0..=MAX_REDIRECTS {
        match request(&url, &headers, timeout, RequestMethod::Get, None)? {
            Response::Data(raw) => {
                return serde_json::from_str(&raw)
                    .map_err(|_| "invalid Reverie API response".into());
            }
            Response::Redirect(next) => {
                if !origin_matches(&origin, &http_uri(&next)?) {
                    return Err("Reverie API redirected to a different origin".into());
                }
                url = next;
            }
        }
    }
    Err("Reverie API redirect limit reached".into())
}

pub(super) fn sessions(base: &str, id: &str) -> Result<Value> {
    get(base, Some(id), SESSIONS, "admin", "45").map_err(|error| error.message())
}

pub(super) fn company(base: &str, id: &str, timeout: &str) -> FetchResult<Value> {
    get(base, Some(id), "/api/company", "owner", timeout)
}

pub(super) fn continuity_snapshot(base: &str) -> FetchResult<[Value; 3]> {
    Ok([
        get(base, None, SESSIONS, "admin", "15")?,
        get(base, None, "/api/v1/chatrooms", "admin", "15")?,
        get(base, None, "/api/v1/company", "admin", "15")?,
    ])
}

pub(super) fn resolve_session<'a>(value: &'a Value, prefix: &str) -> Result<&'a Value> {
    if value["success"].as_bool() == Some(false) {
        return Err("Reverie API rejected the session lookup");
    }
    let data = value.get("data").unwrap_or(value);
    let sessions = data.get("sessions").unwrap_or(data);
    let mut matches = sessions
        .as_array()
        .ok_or("invalid Reverie session list")?
        .iter()
        .filter(|session| {
            session["id"]
                .as_str()
                .is_some_and(|id| id.starts_with(prefix))
        });
    let unique = matches.next().filter(|_| matches.next().is_none());
    unique.ok_or("cannot uniquely resolve the current Reverie session")
}
