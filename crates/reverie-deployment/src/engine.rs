//! Fixed Docker Engine HTTP adapter. One request, no automatic mutation retry.
use super::*;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Request, client::conn::http1};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{net::UnixStream, runtime::Runtime};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum ReplyPolicy {
    Json,
    AbsentContainer,
    ContainerOrAbsent,
}

pub(super) struct Engine {
    socket: PathBuf,
    runtime: Runtime,
    initial_website_end: Option<Instant>,
}
impl Engine {
    pub(super) fn new(socket: &Path) -> Result<Self> {
        use std::os::unix::fs::FileTypeExt;
        require(
            std::fs::metadata(socket)?.file_type().is_socket(),
            "DEPLOYMENT_ENGINE_SOCKET_REQUIRED",
        )?;
        Self::client(socket)
    }
    pub(super) fn client(socket: &Path) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        Ok(Self {
            socket: socket.to_owned(),
            runtime,
            initial_website_end: None,
        })
    }
    pub(super) fn json(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        self.json_with_policy(method, path, body, Duration::from_secs(75), 0)
    }
    pub(super) fn restrict_initial_website(&mut self, end: Instant) -> Result<()> {
        require(Instant::now() < end, "DEPLOYMENT_OPERATION_DEADLINE")?;
        self.initial_website_end = Some(
            self.initial_website_end
                .map_or(end, |original| original.min(end)),
        );
        Ok(())
    }
    fn json_with_policy(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
        expected_uid: u32,
    ) -> Result<Value> {
        self.request_with_policy(method, path, body, timeout, expected_uid, ReplyPolicy::Json)
    }
    fn request_with_policy(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
        expected_uid: u32,
        reply: ReplyPolicy,
    ) -> Result<Value> {
        if self.initial_website_end.is_none() {
            return self.runtime.block_on(async {
                tokio::time::timeout(
                    timeout,
                    self.exchange(method, path, body, expected_uid, reply),
                )
                .await
                .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))?
            });
        }
        let end = Instant::now() + timeout;
        let end = self
            .initial_website_end
            .map_or(end, |original| end.min(original));
        require(Instant::now() < end, "DEPLOYMENT_OPERATION_DEADLINE")?;
        self.runtime.block_on(async {
            let result = tokio::time::timeout_at(
                tokio::time::Instant::from_std(end),
                self.exchange(method, path, body, expected_uid, reply),
            )
            .await
            .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))?;
            require(Instant::now() < end, "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN")?;
            result
        })
    }
    async fn exchange(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        expected_uid: u32,
        reply: ReplyPolicy,
    ) -> Result<Value> {
        let stream = UnixStream::connect(&self.socket).await?;
        let peer =
            nix::sys::socket::getsockopt(&stream, nix::sys::socket::sockopt::PeerCredentials)
                .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_PEER_UNKNOWN"))?;
        require(
            peer.uid() == expected_uid,
            "DEPLOYMENT_ENGINE_PEER_NOT_ROOT",
        )?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_TRANSPORT"))?;
        // Both futures belong to this scope. Timeout drops the socket driver
        // as well as the sender; no detached task survives to send later.
        tokio::pin!(connection);
        let request = self.send(&mut sender, method, path, body, reply);
        tokio::pin!(request);
        tokio::select! {
            biased;
            result = &mut request => result,
            // EOF can deliver the final response and complete the driver in
            // the same poll. Drain that same queued response before deciding
            // whether it was lost; the outer timeout still owns both futures.
            _closed = &mut connection => request.await,
        }
    }
    async fn send(
        &self,
        sender: &mut http1::SendRequest<Full<Bytes>>,
        method: &str,
        path: &str,
        body: Option<&Value>,
        reply: ReplyPolicy,
    ) -> Result<Value> {
        let raw = body
            .map(serde_json::to_vec)
            .transpose()?
            .unwrap_or_default();
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost")
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(raw)))
            .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_REQUEST"))?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))?;
        let status = response.status();
        let success =
            if method == "GET" && matches!(path, "/containers/json?all=1" | "/version" | "/info") {
                response.status() == hyper::StatusCode::OK
            } else {
                response.status().is_success()
            };
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) = body.frame().await {
            let frame =
                frame.map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))?;
            if let Ok(data) = frame.into_data() {
                require(
                    bytes.len().saturating_add(data.len()) <= 16 * 1024 * 1024,
                    "DEPLOYMENT_ENGINE_RESPONSE_LIMIT",
                )?;
                bytes.extend_from_slice(&data);
            }
        }
        if matches!(reply, ReplyPolicy::AbsentContainer)
            || matches!(reply, ReplyPolicy::ContainerOrAbsent)
                && status == hyper::StatusCode::NOT_FOUND
        {
            require(
                status == hyper::StatusCode::NOT_FOUND,
                "DEPLOYMENT_OLD_CONTAINER_ABSENCE_UNCONFIRMED",
            )?;
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Missing {
                message: String,
            }
            let missing: Missing = serde_json::from_slice(&bytes)?;
            require(
                !missing.message.is_empty() && missing.message.len() <= 4096,
                "DEPLOYMENT_OLD_CONTAINER_ABSENCE_UNCONFIRMED",
            )?;
            return Ok(Value::Null);
        }
        require(success, "DEPLOYMENT_ENGINE_REFUSED")?;
        if matches!(reply, ReplyPolicy::ContainerOrAbsent) {
            require(status == hyper::StatusCode::OK, "DEPLOYMENT_ENGINE_REFUSED")?;
            let value: Value = serde_json::from_slice(&bytes)?;
            require(value.is_object(), "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN")?;
            return Ok(value);
        }
        if bytes.is_empty() {
            Ok(Value::Null)
        } else {
            Ok(serde_json::from_slice(&bytes)?)
        }
    }
    pub(super) fn container(&self, id: &str) -> Result<Value> {
        self.json("GET", &format!("/containers/{id}/json"), None)
    }
    pub(super) fn container_or_absent(&self, id: &str) -> Result<Option<Value>> {
        model::cid(id)?;
        let value = self.request_with_policy(
            "GET",
            &format!("/containers/{id}/json"),
            None,
            Duration::from_secs(75),
            0,
            ReplyPolicy::ContainerOrAbsent,
        )?;
        Ok((!value.is_null()).then_some(value))
    }
    /// The container the Engine names exactly so, or `None` after its authenticated 404. A
    /// container whose name differs (the Engine also resolves ID prefixes) is refused.
    pub(super) fn named_or_absent(&self, name: &str) -> Result<Option<Value>> {
        require(
            !name.is_empty()
                && name.len() <= 128
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                && name.as_bytes()[0].is_ascii_alphanumeric(),
            "DEPLOYMENT_CONTAINER_NAME_INVALID",
        )?;
        let value = self.request_with_policy(
            "GET",
            &format!("/containers/{name}/json"),
            None,
            Duration::from_secs(75),
            0,
            ReplyPolicy::ContainerOrAbsent,
        )?;
        if value.is_null() {
            return Ok(None);
        }
        require(
            value["Name"] == format!("/{name}"),
            "DEPLOYMENT_ENGINE_METADATA_INVALID",
        )?;
        Ok(Some(value))
    }
    /// Only an authenticated complete HTTP404 from this exact immutable CID.
    /// No error text, empty inventory or transport failure implies absence.
    pub(super) fn require_absent_container(&self, id: &str) -> Result<()> {
        model::cid(id)?;
        self.request_with_policy(
            "GET",
            &format!("/containers/{id}/json"),
            None,
            Duration::from_secs(75),
            0,
            ReplyPolicy::AbsentContainer,
        )
        .map(|_| ())
    }
    pub(super) fn image(&self, id: &str) -> Result<Value> {
        self.json("GET", &format!("/images/{id}/json"), None)
    }
    pub(super) fn stop(&self, id: &str) -> Result<()> {
        self.json("POST", &format!("/containers/{id}/stop?t=30"), None)
            .map(|_| ())
    }
    pub(super) fn start(&self, id: &str) -> Result<()> {
        self.json("POST", &format!("/containers/{id}/start"), None)
            .map(|_| ())
    }
    pub(super) fn rename(&self, id: &str, name: &str) -> Result<()> {
        self.json(
            "POST",
            &format!("/containers/{id}/rename?name={name}"),
            None,
        )
        .map(|_| ())
    }
}
