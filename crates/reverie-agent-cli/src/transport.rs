//! The real office transport: one HTTP/1 exchange a request, never redirected.
use crate::{
    api::{Api, Bounds, Failed, Reply, Request, Response},
    context::Context,
    json::{compact, parse},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http::{HeaderMap, Uri};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use reverie_http::{BoxStream, http1_builder, send_response};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

/// The idle limit of a request that names none.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Headers a command may never set: each names who is calling.
const IDENTITY_HEADERS: [&str; 6] = [
    "authorization",
    "cookie",
    "x-reverie-parent-session",
    "x-reverie-service-token",
    "x-reverie-recovery-assertion",
    "x-reverie-worker-identity",
];
/// The reply headers a binary request reads.
const BINDING_HEADERS: [&str; 5] = [
    "content-type",
    "cache-control",
    "x-reverie-employee-id",
    "x-reverie-session-id",
    "x-reverie-credential-id",
];
/// What a laptop is answered, with 503, while a restarted office has not attached its terminal yet.
pub(crate) const RECONNECTING: &str = "Docker worker identity not ready: the office restarted and is still reconnecting to this laptop. Nothing is wrong with the sign-in; try again in a minute.";
/// The longest a verb waits for that office.
const RECONNECT_WAIT: Duration = Duration::from_secs(90);
const RECONNECT_POLL: Duration = Duration::from_secs(3);

/// `application/x-www-form-urlencoded`, as `URLSearchParams` writes a value.
pub(crate) fn form_encode(output: &mut String, value: &str) {
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                output.push(char::from(byte));
            }
            b' ' => output.push('+'),
            _ => output.push_str(&format!("%{byte:02X}")),
        }
    }
}

/// `encodeURIComponent`.
pub(crate) fn encode_component(value: &str) -> String {
    let mut output = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => output.push(char::from(byte)),
            _ => output.push_str(&format!("%{byte:02X}")),
        }
    }
    output
}

/// The request target: the path as given and its query.
pub(crate) fn target(request: &Request) -> String {
    let mut target = request.path.clone();
    for (index, (key, value)) in request.query.iter().enumerate() {
        let joined = index > 0 || target.contains('?');
        target.push(if joined { '&' } else { '?' });
        form_encode(&mut target, key);
        target.push('=');
        form_encode(&mut target, value);
    }
    target
}

/// The headers of one request, in the order the caller's own come first.
pub(crate) fn headers(
    context: &Context,
    request: &Request,
) -> Result<Vec<(String, String)>, Failed> {
    let mut headers = vec![("Accept".to_owned(), "application/json".to_owned())];
    if !context.self_id.is_empty() {
        headers.push(("X-Reverie-Parent-Session".into(), context.self_id.clone()));
    }
    if let Some(identity) = &context.worker_identity {
        if context.auth.is_some() {
            return Err("Worker and human credentials cannot be mixed".into());
        }
        headers.push(("x-reverie-worker-identity".into(), identity.clone()));
    } else if let Some(auth) = &context.auth {
        let pair = Zeroizing::new(format!("{}:{}", auth.username, auth.password));
        headers.push((
            "Authorization".into(),
            format!("Basic {}", STANDARD.encode(pair.as_bytes())),
        ));
    }
    for (name, value) in &request.headers {
        headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        headers.push(((*name).to_owned(), value.clone()));
    }
    Ok(headers)
}

/// A path the office's own origin answers; anything else could carry the credential elsewhere.
fn same_origin_path(path: &str) -> bool {
    let mut bytes = path.bytes();
    bytes.next() == Some(b'/')
        && !matches!(bytes.next(), Some(b'/' | b'\\'))
        && !path
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ' || byte == b'#')
}

fn refused(context: &Context, request: &Request) -> Option<Failed> {
    let overrides = request.headers.iter().any(|(name, _)| {
        IDENTITY_HEADERS
            .iter()
            .any(|own| name.eq_ignore_ascii_case(own))
    });
    if context.worker_identity.is_some() && (overrides || !same_origin_path(&request.path)) {
        return Some("Worker credential target or header override refused".into());
    }
    let valid = |bounds: &Bounds| bounds.max_bytes > 0 && !bounds.deadline.is_zero();
    let bounds = request.binary.or(request.bounds);
    if !same_origin_path(&request.path) || bounds.is_some_and(|bounds| !valid(&bounds)) {
        return Some(if bounds.is_some() {
            "invalid bounded download request".into()
        } else {
            "Invalid URL".into()
        });
    }
    None
}

async fn connect(uri: &Uri) -> Result<BoxStream, Failed> {
    let host = uri.host().ok_or("Invalid URL")?.trim_matches(['[', ']']);
    let (secure, default_port) = match uri.scheme_str() {
        Some("https") => (true, 443),
        Some("http") => (false, 80),
        _ => return Err("Invalid URL".into()),
    };
    let port = uri.port_u16().unwrap_or(default_port);
    let stream = TcpStream::connect((host, port))
        .await
        .map_err(|error| Failed(format!("connect {host}:{port} failed: {error}")))?;
    if secure {
        tls::office_tls(host, stream)
            .await
            .map_err(|error| Failed(format!("TLS to {host}:{port} failed: {error}")))
    } else {
        Ok(Box::new(stream))
    }
}

/// What the reply's own headers allow before any of its body is read.
fn admitted(request: &Request, status: u16, head: &HeaderMap) -> Result<Option<usize>, Failed> {
    let declared = head
        .get(http::header::CONTENT_LENGTH)
        .map(|value| value.to_str().unwrap_or("?").to_owned());
    let digits = |text: &String| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let expected = if request.binary.is_some() && status == 200 {
        let encoded = head
            .get(http::header::CONTENT_ENCODING)
            .is_some_and(|value| value != "identity");
        match &declared {
            Some(length) if digits(length) && !encoded => length.parse::<usize>().ok(),
            _ => return Err("download requires an unencoded declared length".into()),
        }
    } else {
        None
    };
    if let (Some(bounds), Some(length)) = (request.binary.or(request.bounds), &declared)
        && (!digits(length)
            || length
                .parse::<usize>()
                .map_or(true, |n| n > bounds.max_bytes))
    {
        return Err("download exceeds byte limit".into());
    }
    Ok(expected)
}

async fn body(
    request: &Request,
    mut incoming: Incoming,
    idle: Duration,
) -> Result<Zeroizing<Vec<u8>>, Failed> {
    let limit = request
        .binary
        .or(request.bounds)
        .map(|bounds| bounds.max_bytes);
    let mut bytes = Zeroizing::new(Vec::new());
    loop {
        let frame = tokio::time::timeout(idle, incoming.frame())
            .await
            .map_err(|_| timed_out(idle))?;
        let Some(frame) = frame else {
            return Ok(bytes);
        };
        let frame = frame.map_err(|error| Failed(format!("the reply ended early: {error}")))?;
        if let Some(data) = frame.data_ref() {
            if limit.is_some_and(|limit| bytes.len() + data.len() > limit) {
                return Err("download exceeds byte limit".into());
            }
            bytes.extend_from_slice(data);
        }
    }
}

fn timed_out(idle: Duration) -> Failed {
    Failed(format!("request timed out after {} ms", idle.as_millis()))
}

async fn exchange(context: &Context, request: &Request) -> Reply {
    let idle = request.timeout.unwrap_or(DEFAULT_TIMEOUT);
    let base: Uri = context
        .api_url
        .parse()
        .map_err(|_| Failed::from("Invalid URL"))?;
    let authority = base.authority().ok_or("Invalid URL")?.clone();
    let stream = tokio::time::timeout(idle, connect(&base))
        .await
        .map_err(|_| timed_out(idle))??;
    let (mut sender, connection) = http1_builder()
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|error| Failed(format!("the office connection failed: {error}")))?;
    let payload = request.body.as_ref().map(compact).map(Zeroizing::new);
    let mut builder = http::Request::builder()
        .method(request.method.as_str())
        .uri(target(request))
        .header("Host", authority.as_str())
        .header("Accept-Encoding", "identity")
        .header("Connection", "close");
    for (name, value) in headers(context, request)? {
        builder = builder.header(name, value);
    }
    if payload.is_some() {
        builder = builder.header("Content-Type", "application/json");
    }
    let outgoing = builder
        .body(Full::new(Bytes::copy_from_slice(
            payload.as_ref().map_or(&[][..], |text| text.as_bytes()),
        )))
        .map_err(|_| Failed::from("Invalid request"))?;
    let driver = tokio::spawn(connection);
    let result = async {
        let reply = tokio::time::timeout(idle, send_response(&mut sender, outgoing, false))
            .await
            .map_err(|_| timed_out(idle))?
            .map_err(|error| Failed(format!("the office did not answer: {error}")))?;
        let status = reply.status().as_u16();
        let (head, incoming) = reply.into_parts();
        let expected = admitted(request, status, &head.headers)?;
        let bytes = body(request, incoming, idle).await?;
        if request.binary.is_none() {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            return Ok(Response {
                status,
                json: parse(&text),
                text,
                ..Response::default()
            });
        }
        if expected.is_some_and(|expected| expected != bytes.len()) {
            return Err("download length mismatch".into());
        }
        let headers = BINDING_HEADERS
            .iter()
            .filter_map(|name| {
                let value = head.headers.get(*name)?.to_str().ok()?;
                Some(((*name).to_owned(), value.to_owned()))
            })
            .collect();
        Ok(Response {
            status,
            bytes: Some(bytes),
            headers,
            ..Response::default()
        })
    }
    .await;
    driver.abort();
    let _ = driver.await;
    result
}

/// The office over HTTP, as this process reaches it.
pub(crate) struct Http;

impl Api for Http {
    fn request(&mut self, context: &Context, request: &Request) -> Reply {
        if let Some(failure) = refused(context, request) {
            return Err(failure);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Failed(error.to_string()))?;
        runtime.block_on(async {
            match request.binary.or(request.bounds) {
                Some(bounds) => tokio::time::timeout(bounds.deadline, exchange(context, request))
                    .await
                    .map_err(|_| Failed::from("download deadline exceeded"))?,
                None => exchange(context, request).await,
            }
        })
    }
}

/// A transport that waits out an office restart. Until a laptop's turn the office answers it 503
/// before any route runs, so nothing was done and the same request is sent again. Only a laptop's
/// own calls wait; any other answer, and a failed connection, pass through unchanged.
pub(crate) struct Reconnecting<'a, A: Api> {
    pub(crate) inner: A,
    pub(crate) sleep: &'a mut dyn FnMut(Duration),
    pub(crate) now: &'a mut dyn FnMut() -> Instant,
    /// Told once, before the first wait.
    pub(crate) notice: &'a mut dyn FnMut(&str),
}

fn reconnecting(response: &Response) -> bool {
    response.status == 503 && response.text.trim() == RECONNECTING
}

impl<A: Api> Api for Reconnecting<'_, A> {
    fn request(&mut self, context: &Context, request: &Request) -> Reply {
        let started = (self.now)();
        let mut response = self.inner.request(context, request)?;
        let mut waited = false;
        while context.worker_identity.is_some() && reconnecting(&response) {
            if (self.now)().duration_since(started) + RECONNECT_POLL > RECONNECT_WAIT {
                break;
            }
            if !waited {
                (self.notice)(&format!(
                    "The office restarted and is reconnecting to this laptop; waiting for it (up to {} s).",
                    RECONNECT_WAIT.as_secs()
                ));
            }
            waited = true;
            (self.sleep)(RECONNECT_POLL);
            response = self.inner.request(context, request)?;
        }
        Ok(response)
    }
}

/// The web outside the office, for the one command that reads GitHub. Every read of one command
/// shares its deadline.
pub(crate) struct LiveWeb {
    limit: Duration,
    /// Set by the first read.
    deadline: Option<tokio::time::Instant>,
}

impl LiveWeb {
    pub(crate) fn within(limit: Duration) -> Self {
        Self {
            limit,
            deadline: None,
        }
    }
}

async fn fetch(
    url: &str,
    headers: &[(&'static str, Zeroizing<String>)],
) -> Result<crate::github::WebReply, ()> {
    let uri: Uri = url.parse().map_err(|_| ())?;
    let authority = uri.authority().ok_or(())?.clone();
    if uri.scheme_str() != Some("https") {
        return Err(());
    }
    let stream = connect(&uri).await.map_err(|_| ())?;
    let (mut sender, connection) = http1_builder()
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|_| ())?;
    let mut builder = http::Request::builder()
        .method("GET")
        .uri(uri.path_and_query().map_or("/", |target| target.as_str()))
        .header("Host", authority.as_str())
        .header("Accept-Encoding", "identity")
        .header("Connection", "close");
    for (name, value) in headers {
        let mut value = http::HeaderValue::from_str(value).map_err(|_| ())?;
        value.set_sensitive(true);
        builder = builder.header(*name, value);
    }
    let outgoing = builder.body(Full::new(Bytes::new())).map_err(|_| ())?;
    let driver = tokio::spawn(connection);
    let result = async {
        let reply = send_response(&mut sender, outgoing, false)
            .await
            .map_err(|_| ())?;
        let text = |name: http::HeaderName| {
            reply
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let (status, location, link) = (
            reply.status().as_u16(),
            text(http::header::LOCATION),
            text(http::header::LINK),
        );
        let mut incoming = reply.into_body();
        let mut body = Vec::new();
        while let Some(frame) = incoming.frame().await {
            let frame = frame.map_err(|_| ())?;
            let Some(data) = frame.data_ref() else {
                continue;
            };
            if body.len() + data.len() > crate::github::MAX_BYTES {
                return Err(());
            }
            body.extend_from_slice(data);
        }
        Ok(crate::github::WebReply {
            status,
            location,
            link,
            body,
        })
    }
    .await;
    driver.abort();
    let _ = driver.await;
    result
}

impl crate::github::Web for LiveWeb {
    fn get(
        &mut self,
        url: &str,
        headers: &[(&'static str, Zeroizing<String>)],
    ) -> Result<crate::github::WebReply, ()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ())?;
        let limit = self.limit;
        let deadline = *self
            .deadline
            .get_or_insert_with(|| tokio::time::Instant::now() + limit);
        runtime.block_on(async {
            tokio::time::timeout_at(deadline, fetch(url, headers))
                .await
                .map_err(|_| ())?
        })
    }
}

#[cfg(test)]
mod tests;
mod tls;
