//! Access the Office using the packaged HTTP/TLS client.
use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderValue, Uri};
use reverie_office_cli::{
    OfficeRequest, Origin, ReadError, RequestMethod, SessionReply, selected_worker_identity,
};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    io::{Read, Write},
    process::{Child, Command, ExitCode, Stdio},
};
use zeroize::Zeroizing;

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

/// What one exchange sends and whether the reply must include its header.
struct Exchange<'a> {
    url: &'a str,
    headers: &'a str,
    timeout: &'a str,
    method: RequestMethod,
    body: Option<&'a str>,
    /// Sign-in receives its session only as a response cookie.
    head: bool,
}

fn curl(request: &Exchange<'_>) -> Result<Child> {
    let Exchange {
        url,
        timeout,
        method,
        ..
    } = *request;
    let head: &[&str] = if request.head {
        &["--include", "--suppress-connect-headers"]
    } else {
        &[]
    };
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
        .args(head)
        .args(if request.body.is_some() {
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

/// Run one exchange and return everything the client printed.
fn transcript(request: &Exchange<'_>) -> FetchResult<String> {
    let mut child = curl(request)?;
    // A sign-in body carries the password.
    let config = request
        .body
        .map(|body| Zeroizing::new(post_input(request.headers, body)));
    let input = config
        .as_ref()
        .map_or(request.headers, |config| config.as_str());
    let response = exchange(&mut child, input);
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
    String::from_utf8(response).map_err(|_| "invalid Reverie API response".into())
}

/// Read the body, status and redirect target the client printed after any header.
fn outcome(response: &str) -> FetchResult<Response> {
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

fn request(
    url: &str,
    headers: &str,
    timeout: &str,
    method: RequestMethod,
    body: Option<&str>,
) -> FetchResult<Response> {
    outcome(&transcript(&Exchange {
        url,
        headers,
        timeout,
        method,
        body,
        head: false,
    })?)
}

pub(super) fn client_entry(raw: impl Iterator<Item = OsString>) -> ExitCode {
    reverie_office_cli::entry(
        raw,
        Origin::Host,
        read,
        Some(crate::terminal_watch::watch),
        Some(sign_in),
    )
}

fn header_lines(read: &OfficeRequest<'_>) -> String {
    read.headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\n"))
        .collect()
}

/// Split the final response header from what follows it and return the cookies it set.
fn response_cookies(mut transcript: &str) -> Option<(Vec<String>, &str)> {
    loop {
        let (head, rest) = transcript.split_once("\r\n\r\n")?;
        let mut lines = head.split("\r\n");
        let status = lines.next()?.strip_prefix("HTTP/")?.split(' ').nth(1)?;
        // An interim response precedes the one that answers the request.
        if !status.starts_with('1') {
            let cookies = lines
                .filter_map(|line| line.split_once(':'))
                .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
                .map(|(_, value)| value.trim().to_owned())
                .collect();
            return Some((cookies, rest));
        }
        transcript = rest;
    }
}

/// Send one sign-in request. A redirect is never followed with credentials.
fn sign_in(read: OfficeRequest<'_>) -> std::result::Result<SessionReply, ReadError> {
    let printed = transcript(&Exchange {
        url: read.url,
        headers: &header_lines(&read),
        timeout: "20",
        method: read.method,
        body: read.body,
        head: true,
    })
    .map_err(|_| ReadError::Unavailable)?;
    let (cookies, rest) = response_cookies(&printed).ok_or(ReadError::Unavailable)?;
    match outcome(rest) {
        Ok(Response::Data(body)) => Ok(SessionReply { body, cookies }),
        Err(FetchError::Http(status, body)) => Err(ReadError::from_response(status, &body)),
        _ => Err(ReadError::Unavailable),
    }
}

fn read(read: OfficeRequest<'_>) -> std::result::Result<String, ReadError> {
    let headers = header_lines(&read);
    let timeout = read.extended_timeout_seconds().unwrap_or(10).to_string();
    match request(read.url, &headers, &timeout, read.method, read.body) {
        Ok(Response::Data(value)) => Ok(value),
        Err(FetchError::Http(status, body))
            if read.body.is_some()
                || read.url.ends_with(reverie_office_cli::JOURNAL_BRIEF_PATH) =>
        {
            Err(ReadError::from_response(status, &body))
        }
        Err(FetchError::Http(status, _)) => Err(ReadError::Status(status)),
        _ => Err(ReadError::Unavailable),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_reads_cookies_only_from_the_response_that_answers() {
        let printed = concat!(
            "HTTP/1.1 103 Early Hints\r\nSet-Cookie: reverie_owner=early\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n",
            "set-cookie: reverie_owner=kept; Path=/; HttpOnly\r\n",
            "Set-Cookie:reverie_owner_device=device; Path=/api/owner\r\n\r\n",
            "{\"note\":\"HTTP/1.1 200 OK\\r\\n\\r\\nSet-Cookie: body\"}\n200\n",
        );
        let (cookies, rest) = response_cookies(printed).unwrap();
        assert_eq!(
            cookies,
            [
                "reverie_owner=kept; Path=/; HttpOnly",
                "reverie_owner_device=device; Path=/api/owner"
            ]
        );
        assert!(matches!(outcome(rest), Ok(Response::Data(body)) if body.starts_with("{\"note\"")));

        let (cookies, rest) =
            response_cookies("HTTP/2 401 \r\ndate: now\r\n\r\n{}\n401\n").unwrap();
        assert!(cookies.is_empty());
        assert!(matches!(outcome(rest), Err(FetchError::Http(401, body)) if body == "{}"));
        for malformed in ["", "{}\n200\n", "HTTP/1.1 100 Continue\r\n\r\n{}\n200\n"] {
            assert!(response_cookies(malformed).is_none(), "{malformed:?}");
        }
    }
}
