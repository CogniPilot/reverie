//! Read Claude quota metadata using the exact installed account and a fixed HTTPS origin.
#[cfg(test)]
mod tests;

use http::{HeaderValue, Request, StatusCode, header};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{
    body::{Bytes, Incoming},
    client::conn::http1,
};
use hyper_util::rt::TokioIo;
use reverie_contracts::{
    plan_install_receipt::Provider,
    provider_usage::{Usage, claude},
};
use reverie_http::{Stream, platform_tls};
use serde_json::Value;
use std::{
    fs::OpenOptions,
    future::pending,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpStream, task::spawn_blocking, time::timeout};

const HOST: &str = "api.anthropic.com";
const PATH: &str = "/api/oauth/usage";
const DEADLINE: Duration = Duration::from_secs(10);
const BODY_LIMIT: usize = 64 * 1024;
const FILE_LIMIT: usize = 512 * 1024;
const READ_LOGIN: &str = "Claude login could not be read. Sign in again.";
const MISSING: &str = "Claude subscription login is missing. Sign in again.";
const EXPIRED: &str = "Claude login expired. Sign in again to refresh usage.";
const SCOPE: &str =
    "Claude login cannot read plan usage. Sign in again with your subscription account.";
const REFUSED: &str = "Claude refused the usage login. Sign in again.";
const RATE_LIMITED: &str = "Claude usage is rate limited. Reverie will retry in five minutes.";
const TEMPORARY: &str =
    "Claude usage is temporarily unavailable. Reverie will retry in five minutes.";
const FAILED: &str =
    "Claude usage could not be read. Check the connection; Reverie will retry in five minutes.";
const NO_WINDOWS: &str = "Claude returned no plan usage windows. Check your subscription account.";

pub struct Reading {
    pub usage: Option<Usage>,
    pub usage_error: Option<&'static str>,
}

pub async fn read(config: &Path) -> Reading {
    let outcome = match timeout(DEADLINE, collect(config)).await {
        Ok(result) => result,
        Err(_) => Err(FAILED),
    };
    match outcome {
        Ok(usage) => Reading {
            usage: Some(usage),
            usage_error: None,
        },
        Err(error) => Reading {
            usage: None,
            usage_error: Some(error),
        },
    }
}

type Result<T> = std::result::Result<T, &'static str>;

async fn collect(config: &Path) -> Result<Usage> {
    if !config.is_absolute() {
        return Err(READ_LOGIN);
    }
    let path = config.join(Provider::Anthropic.credential());
    let authorization = spawn_blocking(move || authorize(&path))
        .await
        .map_err(|_| READ_LOGIN)??;
    let stream = TcpStream::connect((HOST, 443)).await.map_err(|_| FAILED)?;
    let stream = platform_tls(HOST, stream).await.map_err(|_| FAILED)?;
    request(stream, authorization).await
}

fn authorize(path: &Path) -> Result<HeaderValue> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| READ_LOGIN)?;
    if !file.metadata().map_err(|_| READ_LOGIN)?.is_file() {
        return Err(READ_LOGIN);
    }
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| READ_LOGIN)?;
    if bytes.len() > FILE_LIMIT {
        return Err(READ_LOGIN);
    }
    let json: Value = serde_json::from_slice(&bytes).map_err(|_| READ_LOGIN)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| READ_LOGIN)?;
    login_header(&json["claudeAiOauth"], now.as_millis() as f64)
}

fn login_header(login: &Value, now: f64) -> Result<HeaderValue> {
    let token = login["accessToken"]
        .as_str()
        .filter(|token| !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic()))
        .ok_or(MISSING)?;
    let expires = login["expiresAt"].as_f64().ok_or(EXPIRED)?;
    if expires <= now {
        return Err(EXPIRED);
    }
    if login["scopes"]
        .as_array()
        .is_some_and(|scopes| !scopes.iter().any(|scope| scope == "user:profile"))
    {
        return Err(SCOPE);
    }
    let mut value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| MISSING)?;
    value.set_sensitive(true);
    Ok(value)
}

async fn request(stream: impl Stream + 'static, authorization: HeaderValue) -> Result<Usage> {
    let (mut client, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| FAILED)?;
    let request = Request::get(PATH)
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, authorization)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header(header::ACCEPT, "application/json")
        .body(Empty::<Bytes>::new())
        .map_err(|_| FAILED)?;
    let read = async {
        let reply = client.send_request(request).await.map_err(|_| FAILED)?;
        response(reply.into_parts()).await
    };
    let drive = async {
        let _ = connection.await;
        // The response future owns the result, including any final bytes that
        // Hyper delivered while it closed the connection.
        pending::<Result<Usage>>().await
    };
    tokio::select! { body = read => body, closed = drive => closed }
}

async fn response((parts, body): (http::response::Parts, Incoming)) -> Result<Usage> {
    match parts.status {
        status if status.is_success() => {
            let bytes = Limited::new(body, BODY_LIMIT)
                .collect()
                .await
                .map_err(|_| FAILED)?
                .to_bytes();
            let value = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
            claude::read(&value).ok_or(NO_WINDOWS)
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(REFUSED),
        StatusCode::TOO_MANY_REQUESTS => Err(RATE_LIMITED),
        _ => Err(TEMPORARY),
    }
}
