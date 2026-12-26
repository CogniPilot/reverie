//! Read exact immutable image metadata without starting a Docker CLI child.
use super::{CommandCompletion, CompletionFailure, OUTPUT_LIMIT};
use crate::office_docker_transport::{ExchangeError, PACKAGED_ENGINE_SOCKET, exchange};
use bytes::Bytes;
use http::{Request, StatusCode};
use http_body_util::Full;
use reverie_contracts::worker_image_switch::WorkerImageId;
use serde::Deserialize;
use std::{future::Future, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::UnixStream,
    time::{Instant, timeout_at},
};

const DEADLINE: Duration = Duration::from_secs(90);
const BODY_LIMIT: usize = OUTPUT_LIMIT - 3; // Preserve the bound including the CLI array envelope.

pub(super) struct PinnedImageRead {
    image: WorkerImageId,
    deadline: Instant,
}

impl PinnedImageRead {
    pub(super) fn new(image: WorkerImageId) -> Self {
        Self {
            image,
            deadline: Instant::now() + DEADLINE,
        }
    }

    pub(super) async fn finish(self) -> Result<CommandCompletion, CompletionFailure> {
        self.read(UnixStream::connect(PACKAGED_ENGINE_SOCKET)).await
    }

    async fn read<I: AsyncRead + AsyncWrite + Unpin>(
        self,
        connect: impl Future<Output = std::io::Result<I>>,
    ) -> Result<CommandCompletion, CompletionFailure> {
        if Instant::now() >= self.deadline {
            return Err(CompletionFailure::Deadline);
        }
        timeout_at(self.deadline, async {
            let stream = connect.await.map_err(|_| CompletionFailure::Io)?;
            let (status, body) = exchange(stream, self.request(), BODY_LIMIT).await.map_err(
                |error| match error {
                    ExchangeError::Io => CompletionFailure::Io,
                    ExchangeError::BodyLimit => CompletionFailure::StdoutOverflow,
                },
            )?;
            self.complete(status, &body)
        })
        .await
        .map_err(|_| CompletionFailure::Deadline)?
    }

    fn request(&self) -> Request<Full<Bytes>> {
        Request::get(format!("/v1.45/images/{}/json", self.image.as_str()))
            .header("host", "localhost")
            .header("connection", "close")
            .body(Full::new(Bytes::new()))
            .expect("fixed image inspection target and headers")
    }

    fn complete(
        &self,
        status: StatusCode,
        body: &[u8],
    ) -> Result<CommandCompletion, CompletionFailure> {
        let (exit_code, stdout, stderr) = match status {
            StatusCode::OK => (0, self.exact_json(body)?, String::new()),
            StatusCode::NOT_FOUND => (
                1,
                String::new(),
                format!(
                    "Error response from daemon: No such image: {}\n",
                    self.image.as_str()
                ),
            ),
            _ => (
                1,
                String::new(),
                format!(
                    "Docker image inspection returned HTTP {}\n",
                    status.as_u16()
                ),
            ),
        };
        Ok(CommandCompletion {
            exit_code: Some(exit_code),
            signal: None,
            stdout,
            stderr,
            lost_resource_process: false,
        })
    }

    fn exact_json(&self, body: &[u8]) -> Result<String, CompletionFailure> {
        #[derive(Deserialize)]
        struct Identity<'a> {
            #[serde(rename = "Id")]
            id: &'a str,
        }
        let json = std::str::from_utf8(body).map_err(|_| CompletionFailure::Io)?;
        if !json.trim_start().starts_with('{') {
            return Err(CompletionFailure::Io);
        }
        let identity: Identity<'_> =
            serde_json::from_str(json).map_err(|_| CompletionFailure::Io)?;
        if identity.id != self.image.as_str() {
            return Err(CompletionFailure::Io);
        }
        Ok(format!("[{json}]\n"))
    }
}

#[cfg(test)]
mod tests;
