//! Assemble paired responses from the authenticated console metadata and a front-owned recording.
mod replay;

use super::{RelayBody, matches, unavailable};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{HeaderMap, Method, Response, body::Bytes, header};
use reverie_application::{
    office_sessions::transcripts::pane_response, office_terminals::OfficeTerminals,
};
use reverie_contracts::{
    js_json::{self, Value},
    terminal_lane_v1::RequestId,
};
use reverie_core::terminal_buffer::TerminalBuffer;
use std::time::Instant;

const OUTPUT: &str = "x-reverie-recorded-output";
const REPLAY: &str = "x-reverie-recorded-replay";
const CAPTURE: &str = "x-reverie-recorded-capture";
const REPLAY_REQUEST: &str = "x-reverie-terminal-replay";
const TRANSCRIPT: &str = "x-reverie-recorded-response";
const TRANSCRIPT_REQUEST: &str = "x-reverie-terminal-response";
const MAX_METADATA: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) enum Route {
    Output,
    Replay,
    Transcript,
}

pub(super) fn strip_internal(headers: &mut HeaderMap) {
    for name in [
        OUTPUT,
        REPLAY,
        CAPTURE,
        REPLAY_REQUEST,
        TRANSCRIPT,
        TRANSCRIPT_REQUEST,
    ] {
        headers.remove(name);
    }
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        if method != Method::GET {
            return None;
        }
        if matches("/api/sessions/*/output", path) {
            Some(Self::Output)
        } else if matches("/api/sessions/*/terminal", path) {
            Some(Self::Replay)
        } else if matches("/api/sessions/*/last-response", path) {
            Some(Self::Transcript)
        } else {
            None
        }
    }

    pub(super) fn prepare_request(self, headers: &mut HeaderMap) {
        let key = match self {
            Self::Output => return,
            Self::Replay => REPLAY_REQUEST,
            Self::Transcript => TRANSCRIPT_REQUEST,
        };
        headers.insert(key, header::HeaderValue::from_static("1"));
    }

    fn header(self) -> &'static str {
        match self {
            Self::Output => OUTPUT,
            Self::Replay => REPLAY,
            Self::Transcript => TRANSCRIPT,
        }
    }

    pub(super) async fn finish(
        self,
        terminals: OfficeTerminals,
        mut response: Response<RelayBody>,
        started: Instant,
    ) -> Response<RelayBody> {
        let handle = response.headers_mut().remove(self.header());
        let capture = response.headers_mut().remove(CAPTURE);
        strip_internal(response.headers_mut());
        let Some(handle) = handle.filter(|_| response.status().is_success()) else {
            return response;
        };
        let Ok(snapshot) = self.snapshot(&terminals, &handle) else {
            return unavailable();
        };
        let capture = match capture {
            Some(handle) if matches!(self, Self::Replay) => {
                let Some(capture) = take_snapshot(&terminals, &handle) else {
                    return unavailable();
                };
                Some(capture)
            }
            _ => None,
        };
        let preparing = Instant::now();
        let (mut parts, body) = response.into_parts();
        let Ok(body) = Limited::new(body, MAX_METADATA).collect().await else {
            return unavailable();
        };
        let body = body.to_bytes();
        let Ok(Some(body)) = tokio::task::spawn_blocking(move || {
            self.encode(&body, snapshot.as_ref(), capture.as_ref())
        })
        .await
        else {
            return unavailable();
        };
        if let Self::Replay | Self::Transcript = self {
            complete_timing(&mut parts.headers, started, preparing);
        }
        for name in [
            header::CONTENT_LENGTH,
            header::TRANSFER_ENCODING,
            header::ETAG,
        ] {
            parts.headers.remove(name);
        }
        Response::from_parts(
            parts,
            Full::new(body)
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
    }

    fn snapshot(
        self,
        terminals: &OfficeTerminals,
        handle: &header::HeaderValue,
    ) -> Result<Option<TerminalBuffer>, ()> {
        let text = handle.to_str().map_err(|_| ())?;
        if matches!(self, Self::Replay | Self::Transcript) && text == "empty" {
            return Ok(None);
        }
        take_snapshot(terminals, handle).map(Some).ok_or(())
    }

    fn encode(
        self,
        body: &[u8],
        recording: Option<&TerminalBuffer>,
        capture: Option<&TerminalBuffer>,
    ) -> Option<Bytes> {
        let body = std::str::from_utf8(body).ok()?;
        let Value::Object(mut response) = js_json::parse(body, 128).ok()? else {
            return None;
        };
        let Some(Value::Object(data)) = response.get_mut("data") else {
            return None;
        };
        match self {
            Self::Output => {
                let field @ Value::String(_) = data.get_mut("textOutput")? else {
                    return None;
                };
                let output = recording?;
                *field = Value::String(output.tail(output.len()));
            }
            Self::Replay => *data = replay::compose(data, recording, capture)?,
            Self::Transcript => {
                let Value::Bool(full) = data.get("full")? else {
                    return None;
                };
                *data = pane_response::from_recording(recording, *full);
            }
        }
        let mut encoded = String::new();
        js_json::stringify(&Value::Object(response), &mut encoded);
        Some(Bytes::from(encoded))
    }
}

fn take_snapshot(
    terminals: &OfficeTerminals,
    handle: &header::HeaderValue,
) -> Option<TerminalBuffer> {
    let id = RequestId::try_new(handle.to_str().ok()?.parse().ok()?)?;
    terminals.take_recording_snapshot(id)
}

fn complete_timing(headers: &mut HeaderMap, started: Instant, preparing: Instant) {
    let Some(capture) = headers
        .get("server-timing")
        .and_then(|value| value.to_str().ok())
    else {
        return;
    };
    let timing = format!(
        "{capture}, prepare;dur={:.1}, total;dur={:.1}",
        preparing.elapsed().as_secs_f64() * 1000.0,
        started.elapsed().as_secs_f64() * 1000.0,
    );
    if let Ok(value) = header::HeaderValue::from_str(&timing) {
        headers.insert("server-timing", value);
    }
}
