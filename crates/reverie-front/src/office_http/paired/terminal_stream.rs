//! The browser's read-only fallback, using the same authorization as its replay.
use super::{ConsoleSender, RelayBody, matches, send, unavailable};
use http_body_util::{BodyExt, Empty};
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode, Uri, Version,
    body::{Body, Bytes, Frame, Incoming},
    header::{self, HeaderValue},
};
use reverie_application::office_terminals::OfficeTerminals;
use reverie_contracts::{
    js_json::{self, Value},
    terminal_api::{OUTPUT_EVENT, READY_EVENT, STREAM_TYPE},
    terminal_lane_v1::RequestId,
};
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    sync::{Semaphore, broadcast, mpsc},
    time::{Instant, MissedTickBehavior, interval_at, timeout},
};

pub(super) const SELECT_VIEW: &str = "x-reverie-terminal-view";
const RECHECK: Duration = Duration::from_secs(2);
const LIFETIME: Duration = Duration::from_secs(600);
const REFRESH: Bytes = Bytes::from_static(b"event: refresh\ndata: {}\n\n");
const HEARTBEAT: Bytes = Bytes::from_static(b": office\n\n");

pub(super) fn requested(path: &str, request: &Request<Incoming>) -> bool {
    request.method() == Method::GET
        && matches("/api/sessions/*/terminal/stream", path)
        && request
            .uri()
            .query()
            .is_some_and(|query| query.split('&').any(|field| field == "view=browser"))
}

pub(super) struct Stream {
    terminals: OfficeTerminals,
    seats: Arc<Semaphore>,
}

impl Stream {
    pub(super) fn new(terminals: OfficeTerminals, seats: Arc<Semaphore>) -> Self {
        Self { terminals, seats }
    }

    pub(super) async fn serve(
        self,
        console: ConsoleSender,
        request: Request<Incoming>,
    ) -> Response<RelayBody> {
        let admission = Admission::new(console, request);
        let Some(mut response) = admission.check().await else {
            return unavailable();
        };
        let recording = take_recording(&mut response);
        if response.status() != StatusCode::NO_CONTENT {
            return response.map(BodyExt::boxed_unsync);
        }
        let Some((id, output)) =
            recording.and_then(|id| Some((id, self.terminals.subscribe_recording(id)?)))
        else {
            return unavailable();
        };
        let Ok(seat) = self.seats.try_acquire_owned() else {
            return unavailable();
        };
        let (send, receive) = mpsc::channel(1);
        tokio::spawn(async move {
            let _seat = seat;
            tokio::select! {
                _ = send.closed() => {}
                _ = timeout(LIFETIME, produce(&send, admission, id, output)) => {}
            }
        });
        let mut reply = Response::new(EventBody(receive).boxed_unsync());
        reply
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(STREAM_TYPE));
        reply.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-transform"),
        );
        reply
            .headers_mut()
            .insert("x-accel-buffering", HeaderValue::from_static("no"));
        reply
    }
}

struct Admission {
    console: ConsoleSender,
    uri: Uri,
    version: Version,
    headers: HeaderMap,
}

impl Admission {
    fn new(console: ConsoleSender, request: Request<Incoming>) -> Self {
        let (mut parts, _) = request.into_parts();
        for name in [
            header::ACCEPT_ENCODING,
            header::CONTENT_LENGTH,
            header::TRANSFER_ENCODING,
        ] {
            parts.headers.remove(name);
        }
        parts
            .headers
            .insert(SELECT_VIEW, HeaderValue::from_static("1"));
        Self {
            console,
            uri: parts.uri,
            version: parts.version,
            headers: parts.headers,
        }
    }

    async fn check(&self) -> Option<Response<Incoming>> {
        let mut request = Request::new(
            Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed_unsync(),
        );
        *request.uri_mut() = self.uri.clone();
        *request.version_mut() = self.version;
        *request.headers_mut() = self.headers.clone();
        timeout(RECHECK, send(&self.console, request)).await.ok()?
    }

    async fn still_current(&self, id: RequestId) -> bool {
        let Some(mut response) = self.check().await else {
            return false;
        };
        response.status() == StatusCode::NO_CONTENT && take_recording(&mut response) == Some(id)
    }
}

fn take_recording(response: &mut Response<Incoming>) -> Option<RequestId> {
    let handle = response.headers_mut().remove(SELECT_VIEW)?;
    RequestId::try_new(handle.to_str().ok()?.parse().ok()?)
}

async fn produce(
    send: &mpsc::Sender<Bytes>,
    admission: Admission,
    recording: RequestId,
    mut output: broadcast::Receiver<Arc<[u16]>>,
) {
    if !deliver(
        send,
        Bytes::from(format!("event: {READY_EVENT}\ndata: {{}}\n\n")),
    )
    .await
    {
        return;
    }
    let mut renew = interval_at(Instant::now() + RECHECK, RECHECK);
    renew.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let event = tokio::select! {
            biased;
            _ = renew.tick() => {
                if !admission.still_current(recording).await {
                    break;
                }
                HEARTBEAT
            }
            chunk = output.recv() => match chunk {
                Ok(units) if units.is_empty() => REFRESH,
                Ok(units) => output_event(&units),
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    deliver(send, REFRESH).await;
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        };
        if !deliver(send, event).await {
            break;
        }
    }
}

async fn deliver(send: &mpsc::Sender<Bytes>, bytes: Bytes) -> bool {
    matches!(timeout(RECHECK, send.send(bytes)).await, Ok(Ok(())))
}

fn output_event(units: &[u16]) -> Bytes {
    let mut event = format!("event: {OUTPUT_EVENT}\ndata: {{\"data\":");
    js_json::stringify(&Value::String(units.to_vec()), &mut event);
    event.push_str("}\n\n");
    Bytes::from(event)
}

struct EventBody(mpsc::Receiver<Bytes>);

impl Body for EventBody {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        self.0
            .poll_recv(cx)
            .map(|bytes| bytes.map(|value| Ok(Frame::data(value))))
    }
}
