//! Browser-facing terminal socket. The private console handshake still admits
//! the session and dispatches input receipts. Rust owns display delivery and batching.
use futures_util::{SinkExt, StreamExt, future::BoxFuture};
use hyper::{HeaderMap, Method, Request, header};
use reverie_application::office_terminals::OfficeTerminals;
use reverie_contracts::{
    terminal_api::browser::{OUTPUT_INTERVAL_MS, OutputBatch},
    terminal_lane_v1::RequestId,
};
use std::{future::pending, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::broadcast,
    time::{Duration, Instant, sleep_until, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        protocol::{Role, WebSocketConfig},
    },
};

const MAX_INPUT_MESSAGE: usize = 1024 * 1024;
const MAX_OUTPUT_MESSAGE: usize = 8 * 1024 * 1024;
const PING_INTERVAL: Duration = Duration::from_secs(30);
const PONG_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const OUTPUT_FORMAT: &str = "x-reverie-terminal-output";
const RAW_OUTPUT: &[u8] = b"reverie-terminal-output\0";
const DISPLAY_GRANT: &[u8] = b"reverie-terminal-display\0";
#[cfg(target_os = "linux")]
const RESIZE: &[u8] = b"reverie-terminal-resize\0";
type Display = broadcast::Receiver<Arc<[u16]>>;

pub(super) fn requested<T>(path: &str, request: &Request<T>) -> bool {
    request.method() == Method::GET
        && path
            .strip_prefix("/ws/sessions/")
            .and_then(|tail| tail.strip_suffix("/terminal"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/'))
        && websocket(request.headers())
}

fn websocket(headers: &HeaderMap) -> bool {
    headers
        .get(header::UPGRADE)
        .is_some_and(|upgrade| upgrade.as_bytes().eq_ignore_ascii_case(b"websocket"))
}

pub(super) fn unextended(headers: &HeaderMap) -> bool {
    websocket(headers) && !headers.contains_key(header::SEC_WEBSOCKET_EXTENSIONS)
}

type Socket<S> = WebSocketStream<S>;

pub(super) async fn relay<P, C>(peer: P, console: C, terminals: Option<OfficeTerminals>)
where
    P: AsyncRead + AsyncWrite + Unpin,
    C: AsyncRead + AsyncWrite + Unpin,
{
    let mut peer =
        Socket::from_raw_socket(peer, Role::Server, Some(config(MAX_INPUT_MESSAGE))).await;
    let mut console =
        Socket::from_raw_socket(console, Role::Client, Some(config(MAX_OUTPUT_MESSAGE))).await;
    exchange(&mut peer, &mut console, terminals).await;
}

fn config(read_limit: usize) -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_OUTPUT_MESSAGE + 8192)
        .max_message_size(Some(read_limit))
        .max_frame_size(Some(read_limit))
}

async fn exchange<P, C>(
    peer: &mut Socket<P>,
    console: &mut Socket<C>,
    terminals: Option<OfficeTerminals>,
) where
    P: AsyncRead + AsyncWrite + Unpin,
    C: AsyncRead + AsyncWrite + Unpin,
{
    let mut ping = Heartbeat::new();
    let mut output = Output {
        terminals,
        ..Output::default()
    };
    loop {
        let alive = tokio::select! {
            message = peer.next() => {
                if let Some(Ok(Message::Pong(bytes))) = &message {
                    ping.pong(bytes);
                }
                relay_message(peer, console, message.and_then(Result::ok)).await
            }
            message = console.next() => {
                from_console(console, peer, &mut output, message.and_then(Result::ok)).await
            }
            frame = next_resize(&mut output.resize) => match frame {
                Some(frame) => send(peer, frame).await,
                None => true,
            },
            display = next_display(&mut output.display) => output.handle_display(peer, display).await,
            () = wait_for_batch(output.deadline) => output.flush(peer).await,
            () = sleep_until(ping.deadline()) => {
                let Some(payload) = ping.issue() else { break };
                send(peer, Message::Ping(payload.into())).await
            }
        };
        if !alive {
            break;
        }
    }
}

#[derive(Default)]
struct Output {
    batch: OutputBatch,
    deadline: Option<Instant>,
    display: Option<Display>,
    native_display: bool,
    resize: Option<BoxFuture<'static, Option<Message>>>,
    terminals: Option<OfficeTerminals>,
}

async fn wait_for_batch(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => pending().await,
    }
}

// A slow tmux command must never stall keystrokes, output or heartbeats.
// Borrow the in-flight confirmation so other select branches cannot cancel it.
async fn next_resize(resize: &mut Option<BoxFuture<'static, Option<Message>>>) -> Option<Message> {
    let Some(wait) = resize.as_mut() else {
        return pending().await;
    };
    let reply = wait.await;
    *resize = None;
    reply
}

async fn next_display(
    display: &mut Option<Display>,
) -> Result<Arc<[u16]>, broadcast::error::RecvError> {
    match display {
        Some(display) if display.is_closed() => Err(broadcast::error::RecvError::Closed),
        Some(display) => display.recv().await,
        None => pending().await,
    }
}

impl Output {
    fn select_display(&mut self, grant: &[u8]) -> bool {
        if self.native_display {
            return false;
        }
        let id = std::str::from_utf8(grant)
            .ok()
            .and_then(|id| id.parse().ok())
            .and_then(RequestId::try_new);
        self.display = id.and_then(|id| self.terminals.as_ref()?.take_display_grant(id));
        self.native_display = self.display.is_some();
        self.native_display
    }

    async fn append<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        peer: &mut Socket<S>,
        bytes: &[u8],
    ) -> bool {
        if !bytes.len().is_multiple_of(2) {
            return false;
        }
        let units: Vec<_> = bytes
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        self.append_units(peer, &units).await
    }

    async fn append_units<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        peer: &mut Socket<S>,
        units: &[u16],
    ) -> bool {
        if units.is_empty() {
            return true;
        }
        if let Some(message) = self.batch.append(units) {
            self.deadline = None;
            return send(peer, Message::text(message)).await;
        }
        self.deadline.get_or_insert_with(|| {
            Instant::now() + Duration::from_millis(u64::from(OUTPUT_INTERVAL_MS))
        });
        true
    }

    async fn handle_display<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        peer: &mut Socket<S>,
        display: Result<Arc<[u16]>, broadcast::error::RecvError>,
    ) -> bool {
        match display {
            Ok(units) => self.append_units(peer, &units).await,
            Err(broadcast::error::RecvError::Lagged(_)) => {
                self.batch.discard();
                self.deadline = None;
                send(peer, Message::text(r#"{"t":"r"}"#)).await
            }
            Err(broadcast::error::RecvError::Closed) => {
                // Retiring the display must not retire input receipts already
                // on the private connection. The console can still refuse or
                // settle the exact input without forwarding more terminal text.
                self.batch.discard();
                self.deadline = None;
                self.display = None;
                true
            }
        }
    }

    async fn flush<S: AsyncRead + AsyncWrite + Unpin>(&mut self, peer: &mut Socket<S>) -> bool {
        self.deadline = None;
        match self.batch.flush() {
            Some(message) => send(peer, Message::text(message)).await,
            None => true,
        }
    }
}

async fn from_console<S, D>(
    console: &mut Socket<S>,
    peer: &mut Socket<D>,
    output: &mut Output,
    message: Option<Message>,
) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
    D: AsyncRead + AsyncWrite + Unpin,
{
    if let Some(Message::Binary(bytes)) = &message {
        if let Some(grant) = bytes.strip_prefix(DISPLAY_GRANT) {
            return output.select_display(grant);
        }
        if let Some(raw) = bytes.strip_prefix(RAW_OUTPUT) {
            return output.native_display || output.append(peer, raw).await;
        }
        #[cfg(target_os = "linux")]
        if let Some(request) = bytes.strip_prefix(RESIZE) {
            let Some(owner) = output.terminals.clone() else {
                return true;
            };
            let confirmation = super::terminal_resize::apply(owner, request);
            output.resize = Some(Box::pin(async move {
                let (cols, rows) = confirmation.await.ok()?;
                Some(Message::text(format!(
                    r#"{{"t":"zc","c":{cols},"r":{rows}}}"#
                )))
            }));
            return true;
        }
    }
    if matches!(&message, Some(Message::Text(text)) if matches!(text.as_str(), r#"{"t":"c"}"# | r#"{"t":"r"}"#))
        && !output.flush(peer).await
    {
        return false;
    }
    relay_message(console, peer, message).await
}

struct Heartbeat {
    deadline: Instant,
    sequence: u64,
    outstanding: bool,
}

impl Heartbeat {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + PING_INTERVAL,
            sequence: 0,
            outstanding: false,
        }
    }

    fn deadline(&self) -> Instant {
        self.deadline
    }

    fn issue(&mut self) -> Option<Vec<u8>> {
        if self.outstanding {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.outstanding = true;
        self.deadline = Instant::now() + PONG_TIMEOUT;
        Some(self.sequence.to_be_bytes().to_vec())
    }

    fn pong(&mut self, payload: &[u8]) {
        if self.outstanding && payload == self.sequence.to_be_bytes() {
            self.outstanding = false;
            self.deadline += PING_INTERVAL - PONG_TIMEOUT;
        }
    }
}

async fn relay_message<S, D>(
    source: &mut Socket<S>,
    target: &mut Socket<D>,
    msg: Option<Message>,
) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
    D: AsyncRead + AsyncWrite + Unpin,
{
    match msg {
        Some(message @ (Message::Text(_) | Message::Binary(_))) => send(target, message).await,
        Some(Message::Ping(_)) => {
            matches!(timeout(WRITE_TIMEOUT, source.flush()).await, Ok(Ok(())))
        }
        Some(Message::Pong(_)) => true,
        Some(Message::Close(frame)) => {
            // Tungstenite queues the source acknowledgement when it reads a close.
            let _ = tokio::join!(
                timeout(WRITE_TIMEOUT, source.flush()),
                send(target, Message::Close(frame))
            );
            false
        }
        Some(Message::Frame(_)) | None => false,
    }
}

async fn send<S>(socket: &mut Socket<S>, frame: Message) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    matches!(timeout(WRITE_TIMEOUT, socket.send(frame)).await, Ok(Ok(())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waiting_for_resize_does_not_block_other_events_or_repeat_the_confirmation() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut resize: Option<BoxFuture<'static, Option<Message>>> =
            Some(Box::pin(async move { rx.await.ok() }));
        tokio::select! {
            biased;
            _ = next_resize(&mut resize) => panic!("resize not yet confirmed"),
            () = std::future::ready(()) => {}
        }
        let frame = Message::text("confirmed");
        tx.send(frame.clone()).unwrap();
        assert_eq!(next_resize(&mut resize).await, Some(frame));
        assert!(resize.is_none());
    }

    #[test]
    fn heartbeat_requires_the_current_pong() {
        let mut ping = Heartbeat::new();
        let first = ping.issue().unwrap();
        let first_timeout = ping.deadline();
        ping.pong(&first);
        assert_eq!(
            ping.deadline(),
            first_timeout + PING_INTERVAL - PONG_TIMEOUT
        );

        let second = ping.issue().unwrap();
        assert_ne!(first, second);
        ping.pong(&first);
        assert!(ping.issue().is_none());
        ping.pong(&second);
        assert!(ping.issue().is_some());
    }
}
