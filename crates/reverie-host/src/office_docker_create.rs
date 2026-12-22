//! Fixed packaged Office Engine port for a single container creation.
//! The calling workflow owns authorization and the issued-effect journal.
use bytes::Bytes;
use http::{Request, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use reverie_core::ids::ContainerId;
use serde_json::Value;
use std::{future::Future, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::UnixStream,
};

pub(crate) const PACKAGED_ENGINE_SOCKET: &str = "/run/reverie-engine/docker.sock";
const DEADLINE: Duration = Duration::from_secs(30);
const REQUEST_LIMIT: usize = 1024 * 1024;
const HEADER_LIMIT: usize = 16 * 1024;
const REPLY_LIMIT: usize = 65536;

#[derive(Debug, PartialEq, Eq)]
pub enum CreateResult {
    Created(ContainerId),
    MissingBind(String),
    ConfigRejected,
    DependencyMissing,
    NameConflict,
    Unconfirmed,
}

pub struct CreateRequest {
    target: String,
    configuration: Bytes,
}

impl CreateRequest {
    pub fn prepare(
        name: &str,
        configuration: &[u8],
        office_model: bool,
    ) -> Result<Self, &'static str> {
        if configuration.len() > REQUEST_LIMIT {
            return Err("Boxed Docker configuration exceeds bound");
        }
        if office_model {
            if !model_name(name, configuration) {
                return Err("Fixed office model container required");
            }
        } else if !boxed_name(name) {
            return Err("Fixed boxed destination name required");
        }
        Ok(Self {
            target: format!("/v1.45/containers/create?name={name}"),
            configuration: Bytes::copy_from_slice(configuration),
        })
    }

    /// Consumes the prepared request. An unconfirmed result carries no retry authority.
    pub async fn issue(self) -> CreateResult {
        self.issue_with(UnixStream::connect(PACKAGED_ENGINE_SOCKET), DEADLINE)
            .await
    }

    async fn issue_with<I: AsyncRead + AsyncWrite + Unpin>(
        self,
        connect: impl Future<Output = std::io::Result<I>>,
        deadline: Duration,
    ) -> CreateResult {
        let operation = async {
            let io = connect.await.ok()?;
            let (status, body) = exchange(io, self.request()).await?;
            Some(classify(status, &body, &self.configuration))
        };
        tokio::time::timeout(deadline, operation)
            .await
            .ok()
            .flatten()
            .unwrap_or(CreateResult::Unconfirmed)
    }

    fn request(&self) -> Request<Full<Bytes>> {
        Request::post(&self.target)
            .header("host", "localhost")
            .header("connection", "close")
            .header("content-type", "application/json")
            .header("content-length", self.configuration.len())
            .body(Full::new(self.configuration.clone()))
            .expect("fixed Engine target and header values")
    }
}

fn boxed_name(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix("reverie-boxed-") else {
        return false;
    };
    let allowed = |value: &str| (1..=100).contains(&value.len());
    suffix
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && (allowed(suffix)
            || ["storage-", "anchor-", "pool-", "leaf-"]
                .iter()
                .any(|prefix| suffix.strip_prefix(prefix).is_some_and(allowed)))
}

fn model_name(name: &str, configuration: &[u8]) -> bool {
    let Some(office) = name.strip_suffix("-model") else {
        return false;
    };
    if !(1..=100).contains(&office.len())
        || !office.as_bytes()[0].is_ascii_alphanumeric()
        || !office
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return false;
    }
    serde_json::from_slice::<Value>(configuration).is_ok_and(|value| {
        let labels = &value["Labels"];
        labels["reverie.office.model.office"].as_str() == Some(office)
            && labels["org.reverie.purpose"].as_str() == Some("office-model-v1")
    })
}

async fn exchange<I: AsyncRead + AsyncWrite + Unpin>(
    io: I,
    request: Request<Full<Bytes>>,
) -> Option<(StatusCode, Bytes)> {
    let (mut sender, connection) = http1::Builder::new()
        .max_header_size(HEADER_LIMIT)
        .handshake(TokioIo::new(io))
        .await
        .ok()?;
    let read = async {
        let response = sender.send_request(request).await.ok()?;
        let status = response.status();
        let body = Limited::new(response.into_body(), REPLY_LIMIT)
            .collect()
            .await
            .ok()?;
        Some((status, body.to_bytes()))
    };
    tokio::pin!(read, connection);
    tokio::select! {
        biased;
        result = &mut read => result,
        _ = &mut connection => read.await,
    }
}

fn classify(status: StatusCode, body: &[u8], configuration: &[u8]) -> CreateResult {
    match status {
        StatusCode::CREATED => match created_id(body) {
            Some(id) => CreateResult::Created(id),
            None => CreateResult::Unconfirmed,
        },
        StatusCode::BAD_REQUEST => match missing_target(body, configuration) {
            Some(target) => CreateResult::MissingBind(target),
            None => CreateResult::ConfigRejected,
        },
        StatusCode::NOT_FOUND => CreateResult::DependencyMissing,
        StatusCode::CONFLICT => CreateResult::NameConflict,
        _ => CreateResult::Unconfirmed,
    }
}

fn created_id(body: &[u8]) -> Option<ContainerId> {
    let value: Value = serde_json::from_slice(body).ok()?;
    ContainerId::parse(value.get("Id")?.as_str()?).ok()
}

fn missing_target(body: &[u8], configuration: &[u8]) -> Option<String> {
    const PREFIX: &str = "bind source path does not exist: ";
    let value: Value = serde_json::from_slice(body).ok()?;
    let message = value.get("message")?.as_str()?;
    let source = message.match_indices(PREFIX).find_map(|(index, _)| {
        let path = &message[index + PREFIX.len()..];
        (bounded_path(path) && !path.contains(['\r', '\n', '\0'])).then_some(path)
    })?;
    let configuration: Value = serde_json::from_slice(configuration).ok()?;
    let target = configuration["HostConfig"]["Mounts"]
        .as_array()?
        .iter()
        .find_map(|mount| {
            if mount["Type"].as_str() == Some("bind") && mount["Source"].as_str() == Some(source) {
                mount["Target"].as_str()
            } else {
                None
            }
        })?;
    (bounded_path(target) && !target.bytes().any(|byte| byte.is_ascii_control()))
        .then(|| target.to_owned())
}

fn bounded_path(path: &str) -> bool {
    path.starts_with('/') && path.encode_utf16().count() <= 4096
}

#[cfg(test)]
mod tests;
