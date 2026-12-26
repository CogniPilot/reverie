//! A bounded, read-only SSE stream for the authenticated owner of an Office.
use super::registry::LiveRegistration;
use super::{CHANGED, NOT_FOUND, Office, Problem, Reply, office_socket_name, route_id, session_id};
use crate::office_http::response_with_body;
use http_body_util::BodyExt;
use hyper::{
    Method, Uri,
    body::{Body, Bytes, Frame},
    header,
};
use reverie_contracts::terminal_api::{
    OUTPUT_EVENT, Output, READY_EVENT, STREAM_SUFFIX, STREAM_TYPE,
};
use reverie_contracts::terminal_lane_v1::Registration;
use reverie_core::terminal_control::{
    ControlPolicy, LiveTerminalFilter, LiveTerminalOutput, TerminalUtf8,
};
use reverie_host::tmux_observation::PaneOutput;
use std::{
    convert::Infallible,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    sync::{OwnedSemaphorePermit, mpsc},
    time::{Instant, timeout},
};
use zeroize::Zeroizing;

pub(in crate::office_http) const STREAM_LIFETIME: Duration = Duration::from_secs(600);
const RECHECK: Duration = Duration::from_secs(2);
const STREAM_UNAVAILABLE: Problem = Problem::new(503, "Terminal stream is unavailable");
const HEARTBEAT: Bytes = Bytes::from_static(b": office\n\n");

pub(in crate::office_http) fn stream_id<'a>(method: &Method, uri: &'a Uri) -> Option<&'a str> {
    (method == Method::GET)
        .then(|| route_id(uri, STREAM_SUFFIX))
        .flatten()
}

pub(super) struct LivePane {
    office: Arc<Office>,
    id: String,
    cookie: Zeroizing<String>,
    next_check: Instant,
    pane: LiveRegistration,
    registration: Option<Registration>,
    output: PaneOutput,
}

impl LivePane {
    fn confirm_registration(&self) -> Result<(), Problem> {
        self.office.confirm_terminal_registration(
            &self.id,
            &self.pane.binding,
            self.registration.as_ref(),
        )
    }

    pub(super) async fn confirm_identity(&self) -> Result<(), Problem> {
        self.office
            .confirm_terminal(&self.id, &self.pane, Some(&self.cookie))
            .await?;
        self.confirm_registration()
    }

    pub(super) async fn history(&mut self) -> Result<Vec<u8>, Problem> {
        let history = self.output.history().await.ok_or(CHANGED)?;
        self.confirm_identity().await?;
        Ok(history)
    }

    pub(super) async fn next(&mut self) -> Result<Option<Vec<u8>>, Problem> {
        let output = self.output.next_batch().await;
        if self
            .office
            .terminals
            .recovery
            .lock()
            .await
            .panes
            .input(&self.id, &self.pane)
            .is_none()
        {
            return Err(CHANGED);
        }
        if Instant::now() >= self.next_check {
            self.confirm_identity().await?;
            self.next_check = Instant::now() + RECHECK;
        } else {
            self.confirm_registration()?;
        }
        Ok(output)
    }
}

impl Office {
    pub(in crate::office_http) async fn terminal_stream(
        self: &Arc<Self>,
        raw_id: &str,
        token: Option<&str>,
    ) -> Result<Reply, Problem> {
        self.require_mux_owner(token).await?;
        let id = session_id(raw_id)?;
        let permit = self
            .terminals
            .streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| STREAM_UNAVAILABLE)?;
        let live = self.open_live_pane(id, token).await?;
        Ok(stream_reply(live, permit))
    }

    pub(super) async fn open_live_pane(
        self: &Arc<Self>,
        id: String,
        token: Option<&str>,
    ) -> Result<LivePane, Problem> {
        let cookie = token
            .map(|value| Zeroizing::new(value.to_owned()))
            .ok_or(Problem::new(401, "Sign in first"))?;
        let probe = self.pane_probe(&id).await;
        let Some(binding) = self.terminal_binding(&id).await? else {
            self.require_mux_owner(token).await?;
            self.terminals.recovery.lock().await.panes.missing(probe);
            return Err(NOT_FOUND);
        };
        if binding.remote {
            return Err(Problem::new(
                503,
                "Remote terminal streaming is unavailable",
            ));
        }
        let registration = self.terminal_registration(&id, &binding)?;
        let socket = office_socket_name();
        let pane = self
            .observe_terminal(&id, &binding, probe, token)
            .await?
            .ok_or(CHANGED)?;
        let output = PaneOutput::open(&socket, &pane.pane).await.ok_or(CHANGED)?;
        let live = LivePane {
            office: self.clone(),
            id,
            cookie,
            next_check: Instant::now() + RECHECK,
            pane,
            registration,
            output,
        };
        live.confirm_identity().await?;
        Ok(live)
    }
}

fn stream_reply(pane: LivePane, permit: OwnedSemaphorePermit) -> Reply {
    let (send, receive) = mpsc::channel(1);
    tokio::spawn(async move {
        let _permit = permit;
        tokio::select! {
            _ = send.closed() => {}
            _ = timeout(STREAM_LIFETIME, produce(&send, pane)) => {}
        }
    });
    let mut reply = response_with_body(200, STREAM_TYPE, EventBody(receive).boxed_unsync());
    reply.headers_mut().insert(
        header::CONNECTION,
        header::HeaderValue::from_static("close"),
    );
    reply
}

async fn produce(send: &mpsc::Sender<Bytes>, mut pane: LivePane) {
    let ready = Bytes::from(format!("event: {READY_EVENT}\ndata: {{}}\n\n"));
    if send.send(ready).await.is_err() {
        return;
    }
    let mut terminal = LiveOutput::default();
    while let Ok(Some(bytes)) = pane.next().await {
        let event = if bytes.is_empty() {
            Some(HEARTBEAT)
        } else {
            terminal.event(&bytes)
        };
        if let Some(event) = event
            && !matches!(timeout(RECHECK, send.send(event)).await, Ok(Ok(())))
        {
            break;
        }
    }
}

struct EventBody(mpsc::Receiver<Bytes>);

impl Body for EventBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0
            .poll_recv(cx)
            .map(|bytes| bytes.map(|value| Ok(Frame::data(value))))
    }
}

#[derive(Default)]
pub(super) struct LiveOutput {
    utf8: TerminalUtf8,
    controls: LiveTerminalFilter,
}

impl LiveOutput {
    pub(super) fn text(&mut self, bytes: &[u8]) -> Option<Vec<u16>> {
        let text: Vec<u16> = self.utf8.feed(bytes).encode_utf16().collect();
        let data = match self.controls.feed(&text, ControlPolicy::AlternateScreen) {
            LiveTerminalOutput::Original => text,
            LiveTerminalOutput::Deferred => return None,
            LiveTerminalOutput::Filtered { text, .. } => text,
        };
        (!data.is_empty()).then_some(data)
    }

    fn event(&mut self, bytes: &[u8]) -> Option<Bytes> {
        let data = self.text(bytes)?;
        let json = serde_json::to_string(&Output {
            data: String::from_utf16_lossy(&data),
        })
        .ok()?;
        Some(Bytes::from(format!(
            "event: {OUTPUT_EVENT}\ndata: {json}\n\n"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_output_as_json_and_preserves_split_unicode_and_controls() {
        let mut output = LiveOutput::default();
        assert!(output.event(b"\x1b[?10").is_none());
        assert!(output.event(b"49h\xf0\x9f").is_none());
        let event = output.event(b"\x99\x82\r\n\\\xff").unwrap();
        assert_eq!(
            event,
            Bytes::from_static("event: output\ndata: {\"data\":\"🙂\\r\\n\\\\�\"}\n\n".as_bytes()),
        );
    }
}
