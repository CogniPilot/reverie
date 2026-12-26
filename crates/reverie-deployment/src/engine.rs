//! Fixed Docker Engine HTTP adapter. One request, no automatic mutation retry.
use super::*;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Request, client::conn::http1};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};
use tokio::{net::UnixStream, runtime::Runtime};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum ReplyPolicy {
    Json,
    StopCompatibleTrial,
    PromoteTrialRestart,
    Stream(LogChannel),
    AbsentContainer,
    ContainerOrAbsent,
    /// One small text file out of a container's filesystem, or its authenticated 404.
    FileOrAbsent,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum LogChannel {
    Output = 1,
    #[cfg(test)]
    Error = 2,
}

pub(super) struct Engine {
    socket: PathBuf,
    runtime: Runtime,
    initial_website_end: Option<Instant>,
    cutover: Mutex<Option<CutoverScope>>,
    lost: LostMutations,
}

#[derive(Clone, Copy)]
struct CutoverScope {
    owner: ThreadId,
    end: Instant,
}
struct CutoverDeadline<'a>(&'a Mutex<Option<CutoverScope>>);
impl Drop for CutoverDeadline<'_> {
    fn drop(&mut self) {
        *locked(self.0) = None;
    }
}

/// Which socket file each request that changes something went through when
/// its response was lost: `None` when it cannot be told. A request whose
/// response is lost may still be carried out later, but only by the daemon
/// that holds the socket file it was queued on. Once the Engine has bound
/// its socket again, a request queued on the replaced file can no longer
/// be accepted by anyone.
#[derive(Default)]
struct LostMutations {
    connected: Mutex<Option<(u64, u64)>>,
    lost: Mutex<Vec<Option<(u64, u64)>>>,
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
            cutover: Mutex::new(None),
            lost: LostMutations::default(),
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
    pub(super) fn deadline(&self) -> Option<Instant> {
        let cutover = locked(&self.cutover)
            .filter(|scope| scope.owner == thread::current().id())
            .map(|scope| scope.end);
        match (self.initial_website_end, cutover) {
            (Some(initial), Some(cutover)) => Some(initial.min(cutover)),
            (initial, cutover) => initial.or(cutover),
        }
    }
    pub(super) fn within_cutover<T>(
        &self,
        end: Instant,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        {
            let mut selected = locked(&self.cutover);
            require(selected.is_none(), "DEPLOYMENT_CUTOVER_ALREADY_ACTIVE")?;
            *selected = Some(CutoverScope {
                owner: thread::current().id(),
                end,
            });
        }
        let _deadline = CutoverDeadline(&self.cutover);
        action()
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
        let mutation = method != "GET";
        if mutation {
            *locked(&self.lost.connected) = None;
        }
        let result = self.dispatch(method, path, body, timeout, expected_uid, reply);
        if result.as_ref().is_err_and(DeploymentError::outcome_unknown) {
            if !mutation {
                return Err(DeploymentError::new(
                    "DEPLOYMENT_ENGINE_OBSERVATION_UNCONFIRMED",
                ));
            }
            let through = locked(&self.lost.connected).take();
            locked(&self.lost.lost).push(through);
        }
        result
    }
    /// Whether every request that changes something and whose response was lost
    /// went through a socket file the Engine has since replaced, so that no
    /// daemon can still accept it. Vacuously true when none was lost.
    pub(super) fn lost_only_to_replaced_socket(&self) -> bool {
        let current = self.socket_file();
        locked(&self.lost.lost)
            .iter()
            .all(|through| through.is_some_and(|file| Some(file) != current))
    }
    fn socket_file(&self) -> Option<(u64, u64)> {
        std::fs::symlink_metadata(&self.socket)
            .ok()
            .map(|info| (info.dev(), info.ino()))
    }
    fn dispatch(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
        expected_uid: u32,
        reply: ReplyPolicy,
    ) -> Result<Value> {
        let Some(deadline) = self.deadline() else {
            return self.runtime.block_on(async {
                tokio::time::timeout(
                    timeout,
                    self.exchange(method, path, body, expected_uid, reply),
                )
                .await
                .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))?
            });
        };
        let end = deadline.min(Instant::now() + timeout);
        require(Instant::now() < end, "DEPLOYMENT_OPERATION_DEADLINE")?;
        self.runtime.block_on(async {
            let result = tokio::time::timeout_at(
                tokio::time::Instant::from_std(end),
                self.exchange(method, path, body, expected_uid, reply),
            )
            .await
            .map_err(|_| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))?;
            // A parsed promotion outcome is needed by recovery even if the
            // clock crosses the deadline before this await resumes.
            let settled_promotion =
                matches!(reply, ReplyPolicy::PromoteTrialRestart) && result.is_ok();
            require(
                settled_promotion || Instant::now() < end,
                "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN",
            )?;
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
        let before = self.socket_file();
        let stream = UnixStream::connect(&self.socket).await?;
        if method != "GET" {
            // The file connected to, when it is the same before and after.
            let after = self.socket_file();
            *locked(&self.lost.connected) = before.filter(|file| Some(*file) == after);
        }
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
        let may_be_absent = matches!(
            reply,
            ReplyPolicy::ContainerOrAbsent | ReplyPolicy::FileOrAbsent
        );
        if matches!(reply, ReplyPolicy::AbsentContainer)
            || may_be_absent && status == hyper::StatusCode::NOT_FOUND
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
        if matches!(reply, ReplyPolicy::PromoteTrialRestart) {
            return trial_restart_response(path, status, &bytes);
        }
        let accepted = match reply {
            ReplyPolicy::StopCompatibleTrial => {
                status == hyper::StatusCode::NO_CONTENT || status == hyper::StatusCode::NOT_MODIFIED
            }
            _ => success,
        };
        require(accepted, "DEPLOYMENT_ENGINE_REFUSED")?;
        if let ReplyPolicy::Stream(channel) = reply {
            return Ok(Value::String(log_output(&bytes, channel)));
        }
        if matches!(reply, ReplyPolicy::FileOrAbsent) {
            return archived_text(&bytes).map(Value::String);
        }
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
    /// The Engine answers a read within `timeout`: a restarted daemon is back.
    pub(super) fn answers(&self, timeout: Duration) -> bool {
        !timeout.is_zero()
            && self
                .json_with_policy("GET", "/version", None, timeout, 0)
                .is_ok()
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
    pub(super) fn disable_trial_restart(&self, id: &str) -> Result<()> {
        self.set_trial_restart(id, "no")
    }
    pub(super) fn promote_trial_restart(&self, id: &str) -> Result<bool> {
        model::cid(id)?;
        self.request_with_policy(
            "POST",
            &format!("/containers/{id}/update"),
            Some(&serde_json::json!({"RestartPolicy":{"Name":"unless-stopped","MaximumRetryCount":0}})),
            Duration::from_secs(3),
            0,
            ReplyPolicy::PromoteTrialRestart,
        )?
        .as_bool()
        .ok_or_else(|| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))
    }
    fn set_trial_restart(&self, id: &str, policy: &str) -> Result<()> {
        model::cid(id)?;
        self.json_with_policy(
            "POST",
            &format!("/containers/{id}/update"),
            Some(&serde_json::json!({"RestartPolicy":{"Name":policy,"MaximumRetryCount":0}})),
            Duration::from_secs(3),
            0,
        )
        .map(|_| ())
    }
    /// A release explicitly qualified for the original office can be stopped
    /// during its reserved recovery window. An already stopped reply is only
    /// sufficient for a container that has no Engine restart policy.
    pub(super) fn stop_compatible_trial(&self, id: &str) -> Result<()> {
        model::cid(id)?;
        self.request_with_policy(
            "POST",
            &format!("/containers/{id}/stop?t=1"),
            None,
            Duration::from_secs(5),
            0,
            ReplyPolicy::StopCompatibleTrial,
        )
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
impl Engine {
    /// Creates a container under `name`, which the caller makes unique.
    pub(super) fn create_named(&self, name: &str, body: &Value) -> Result<String> {
        let created = self.json(
            "POST",
            &format!("/containers/create?name={name}"),
            Some(body),
        )?;
        Ok(model::cid(model::string(&created, "Id")?)?.to_owned())
    }
    /// Waits for the container to exit and returns its exit code.
    pub(super) fn wait(&self, id: &str, timeout: Duration) -> Result<i64> {
        let waited =
            self.json_with_policy("POST", &format!("/containers/{id}/wait"), None, timeout, 0)?;
        waited["StatusCode"]
            .as_i64()
            .ok_or_else(|| DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"))
    }
    /// The last lines the container wrote to standard output.
    pub(super) fn output(&self, id: &str) -> Result<String> {
        self.logs(id, LogChannel::Output, "stdout=1&stderr=0")
    }
    #[cfg(test)]
    pub(super) fn errors(&self, id: &str) -> Result<String> {
        self.logs(id, LogChannel::Error, "stdout=0&stderr=1")
    }
    fn logs(&self, id: &str, channel: LogChannel, streams: &'static str) -> Result<String> {
        model::cid(id)?;
        let output = self.request_with_policy(
            "GET",
            &format!("/containers/{id}/logs?{streams}&tail=64"),
            None,
            Duration::from_secs(75),
            0,
            ReplyPolicy::Stream(channel),
        )?;
        Ok(output.as_str().unwrap_or_default().to_owned())
    }
    pub(super) fn remove(&self, id: &str) -> Result<()> {
        self.json("DELETE", &format!("/containers/{id}?force=1"), None)
            .map(|_| ())
    }
    /// The image the Engine holds under this ID, or `None` when it answers that it has none.
    pub(super) fn image_or_absent(&self, id: &str) -> Result<Option<Value>> {
        model::image_id(id)?;
        let value = self.request_with_policy(
            "GET",
            &format!("/images/{id}/json"),
            None,
            Duration::from_secs(75),
            0,
            ReplyPolicy::ContainerOrAbsent,
        )?;
        Ok((!value.is_null()).then_some(value))
    }
    /// One small text file of a container's filesystem, read through the Engine without starting
    /// anything in it; `None` when the container has no file there. `path` is a fixed absolute
    /// path of plain characters, never a request's.
    pub(super) fn text_file(&self, id: &str, path: &'static str) -> Result<Option<String>> {
        model::cid(id)?;
        require(
            path.starts_with('/')
                && path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b)),
            "DEPLOYMENT_ENGINE_REQUEST",
        )?;
        let value = self.request_with_policy(
            "GET",
            &format!("/containers/{id}/archive?path={path}"),
            None,
            Duration::from_secs(75),
            0,
            ReplyPolicy::FileOrAbsent,
        )?;
        Ok(value.as_str().map(str::to_owned))
    }
}

/// The text of the one regular file an Engine archive of a single path holds: at most 1 MiB of
/// UTF-8. A directory, a link or anything larger is refused.
fn archived_text(bytes: &[u8]) -> Result<String> {
    use std::io::Read;
    let invalid = || DeploymentError::new("DEPLOYMENT_ENGINE_METADATA_INVALID");
    let mut archive = tar::Archive::new(bytes);
    let mut entries = archive.entries().map_err(|_| invalid())?;
    let mut entry = entries.next().ok_or_else(invalid)?.map_err(|_| invalid())?;
    require(
        entry.header().entry_type() == tar::EntryType::Regular && entry.size() <= 1 << 20,
        "DEPLOYMENT_ENGINE_METADATA_INVALID",
    )?;
    let mut text = String::new();
    entry.read_to_string(&mut text).map_err(|_| invalid())?;
    Ok(text)
}

/// Docker's log stream of a container without a terminal: frames of an eight-byte header (the stream, three zero
/// bytes, a big-endian length) and that many bytes. Standard output (stream 1) is kept.
fn trial_restart_response(path: &str, status: hyper::StatusCode, body: &[u8]) -> Result<Value> {
    if status == hyper::StatusCode::OK {
        return Ok(Value::Bool(true));
    }
    let id = path
        .strip_prefix("/containers/")
        .and_then(|path| path.strip_suffix("/update"))
        .ok_or_else(|| DeploymentError::new("DEPLOYMENT_ENGINE_REQUEST"))?;
    require(
        status == hyper::StatusCode::INTERNAL_SERVER_ERROR
            && serde_json::from_slice::<Value>(body).is_ok_and(|value| value == serde_json::json!({
                "message":format!("Cannot update container {id}: cannot update a stopped container")
            })),
        "DEPLOYMENT_ENGINE_REFUSED",
    )?;
    Ok(Value::Bool(false))
}

fn log_output(mut bytes: &[u8], channel: LogChannel) -> String {
    let mut output = Vec::new();
    while let Some((header, rest)) = bytes.split_first_chunk::<8>() {
        let length = usize::try_from(u32::from_be_bytes([
            header[4], header[5], header[6], header[7],
        ]))
        .unwrap_or(usize::MAX)
        .min(rest.len());
        let (frame, after) = rest.split_at(length);
        if header[0] == channel as u8 {
            output.extend_from_slice(frame);
        }
        bytes = after;
    }
    String::from_utf8_lossy(&output).into_owned()
}
fn locked<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
