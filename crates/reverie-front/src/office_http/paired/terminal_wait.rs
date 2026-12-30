//! HTTP lifetime and response for paired session waits.
use super::{ConsoleSender, RelayBody, matches, send, unavailable};
use crate::office_http::json_reply;
use http_body_util::{BodyExt, Empty, Full, Limited};
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode, Uri, Version,
    body::{Bytes, Incoming},
    header,
    http::request::Parts,
};
use reverie_application::{
    office_sessions::waits::{Admitted, Pending},
    office_terminals::OfficeTerminals,
};
use reverie_contracts::{
    js_json::{self, Object, Value},
    terminal_lane_v1::{AttachedSignalWait, HttpWaitGrant as Grant, HttpWaitIntent as Intent},
};
use reverie_core::session_waits::{Completion, Evidence, Kind, Outcome, Signal};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tokio::time::{Instant, interval_at, timeout};

pub(super) const SELECT_TERMINAL_WAIT: &str = "x-reverie-terminal-wait";
pub(super) const INPUT_WAIT_HANDOFF: &str = "x-reverie-input-wait";
const RECHECK: Duration = Duration::from_secs(2);
const SIGNAL_RECHECK: Duration = Duration::from_secs(3);
const MAX_AUTHORIZATION: usize = 128 * 1024;

pub(super) fn requested(method: &Method, path: &str) -> bool {
    match *method {
        Method::GET => {
            matches("/api/sessions/*/wait-output", path) || matches("/api/sessions/*/wait", path)
        }
        Method::POST => matches("/api/sessions/*/input", path),
        _ => false,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputGrant {
    grant: Grant,
    delivery: InputDelivery,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InputDelivery {
    delivered: bool,
    duplicate: bool,
    worker_dead: bool,
    terminal_scope: bool,
}

impl InputDelivery {
    fn self_released(self) -> bool {
        !self.delivered && !self.duplicate
    }

    fn interrupted(self, outcome: &Outcome) -> bool {
        self.terminal_scope
            && matches!(
                outcome,
                Outcome::Aborted
                    | Outcome::Ended
                    | Outcome::Observed(Evidence::Signal(Signal::Exit))
            )
    }
}

fn signal_scope(grant: &Grant) -> Option<AttachedSignalWait> {
    let Intent::Signal {
        until,
        current,
        fresh,
    } = &grant.intent
    else {
        return None;
    };
    Some(AttachedSignalWait {
        registration: grant.registration,
        attachment: grant.attachment?,
        recording: grant.recording,
        wait: grant.wait.clone(),
        until: until.clone(),
        current: *current,
        fresh: *fresh,
    })
}

fn same_session(original: &Grant, current: &Grant) -> bool {
    original.registration == current.registration
        && original.wait.session == current.wait.session
        && original.wait.owner == current.wait.owner
        && original.recording == current.recording
}

fn revoked(original: &Grant, current: &Grant) -> bool {
    match &original.intent {
        Intent::Output { .. } => original.attachment != current.attachment,
        Intent::Signal { until, .. } => {
            (original.hook_epoch != current.hook_epoch || original.attachment != current.attachment)
                && until
                    .iter()
                    .any(|signal| matches!(signal, Signal::Stop | Signal::Blocked))
        }
    }
}

fn ended(original: &Grant, current: &Grant, started: Instant) -> Completion {
    let (kind, outcome) = match &original.intent {
        Intent::Output { .. } => (Kind::Output, Outcome::Ended),
        Intent::Signal { until, .. }
            if current.pane_dead
                && !revoked(original, current)
                && until.contains(&Signal::Exit) =>
        {
            (
                Kind::Signal,
                Outcome::Observed(Evidence::Signal(Signal::Exit)),
            )
        }
        Intent::Signal { .. } => (Kind::Signal, Outcome::Ended),
    };
    Completion {
        kind,
        outcome,
        immediate: false,
        waited_ms: started.elapsed().as_millis() as u64,
        timeout_ms: original.wait.timeout_ms,
    }
}

struct Admission {
    console: ConsoleSender,
    uri: Uri,
    version: Version,
    headers: HeaderMap,
}

enum Authorization {
    Granted(Grant),
    Reply(Response<RelayBody>),
}

enum Observation {
    Complete(Completion),
    Ended(Grant),
    Reply(Response<RelayBody>),
}

impl Admission {
    fn new(console: ConsoleSender, parts: &Parts, uri: Uri) -> Self {
        let mut headers = parts.headers.clone();
        for name in [
            header::ACCEPT_ENCODING,
            header::CONNECTION,
            header::CONTENT_LENGTH,
            header::CONTENT_TYPE,
            header::EXPECT,
            header::TRANSFER_ENCODING,
            header::UPGRADE,
        ] {
            headers.remove(name);
        }
        Self {
            console,
            uri,
            version: parts.version,
            headers,
        }
    }

    async fn check(&self, action: header::HeaderValue) -> Authorization {
        let mut request = Request::new(
            Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed_unsync(),
        );
        *request.uri_mut() = self.uri.clone();
        *request.version_mut() = self.version;
        *request.headers_mut() = self.headers.clone();
        request.headers_mut().insert(SELECT_TERMINAL_WAIT, action);
        let Some(mut response) = send(&self.console, request).await else {
            return Authorization::Reply(unavailable());
        };
        let Some(marker) = response.headers_mut().remove(SELECT_TERMINAL_WAIT) else {
            return Authorization::Reply(response.map(BodyExt::boxed_unsync));
        };
        if response.status() != StatusCode::OK || marker != "authorized" {
            return Authorization::Reply(unavailable());
        }
        let grant = Limited::new(response.into_body(), MAX_AUTHORIZATION)
            .collect()
            .await
            .ok()
            .and_then(|body| serde_json::from_slice(&body.to_bytes()).ok());
        grant.map_or_else(
            || Authorization::Reply(unavailable()),
            Authorization::Granted,
        )
    }

    async fn renew(&self) -> Authorization {
        timeout(
            RECHECK,
            self.check(header::HeaderValue::from_static("renew")),
        )
        .await
        .unwrap_or_else(|_| Authorization::Reply(unavailable()))
    }
}

pub(super) async fn serve(
    console: ConsoleSender,
    request: Request<Incoming>,
    terminals: OfficeTerminals,
) -> Response<RelayBody> {
    if request.method() == Method::POST {
        return serve_input(console, request, terminals).await;
    }
    let (parts, _) = request.into_parts();
    let admission = Admission::new(console, &parts, parts.uri.clone());
    let Some(handoff) = terminals.begin_read_wait() else {
        return failure(
            429,
            "RATE_LIMITED",
            "Too many concurrent wait admissions".to_owned(),
        );
    };
    let original = match admission.check(handoff.id().get().into()).await {
        Authorization::Granted(grant) => grant,
        Authorization::Reply(reply) => return reply,
    };
    let Some((admitted, started)) = handoff.take(&original) else {
        return changed();
    };
    observe(admission, original, admitted, started, None).await
}

async fn serve_input(
    console: ConsoleSender,
    request: Request<Incoming>,
    terminals: OfficeTerminals,
) -> Response<RelayBody> {
    let (mut parts, body) = request.into_parts();
    let scope = parts
        .uri
        .path()
        .strip_suffix("/input")
        .and_then(|base| format!("{base}/wait").parse().ok());
    let handoff = scope.and_then(|uri| {
        Some((
            Admission::new(console.clone(), &parts, uri),
            terminals.begin_input_wait()?,
        ))
    });
    if let Some((_, handoff)) = &handoff {
        parts.headers.remove(header::ACCEPT_ENCODING);
        parts
            .headers
            .insert(INPUT_WAIT_HANDOFF, handoff.id().get().into());
    }
    let Some(mut response) = send(&console, Request::from_parts(parts, body.boxed_unsync())).await
    else {
        return unavailable();
    };
    let Some(marker) = response.headers_mut().remove(INPUT_WAIT_HANDOFF) else {
        return response.map(BodyExt::boxed_unsync);
    };
    let Some((admission, handoff)) = handoff else {
        return unconfirmed_input_wait();
    };
    if response.status() != StatusCode::OK || marker != "authorized" {
        return unconfirmed_input_wait();
    }
    let grant = Limited::new(response.into_body(), MAX_AUTHORIZATION)
        .collect()
        .await
        .ok()
        .and_then(|body| serde_json::from_slice::<InputGrant>(&body.to_bytes()).ok());
    let Some(InputGrant { grant, delivery }) = grant else {
        return unconfirmed_input_wait();
    };
    let Some((admitted, started)) = signal_scope(&grant).and_then(|scope| handoff.take(&scope))
    else {
        return unconfirmed_input_wait();
    };
    observe(admission, grant, admitted, started, Some(delivery)).await
}

async fn observe(
    admission: Admission,
    original: Grant,
    admitted: Admitted,
    started: Instant,
    delivery: Option<InputDelivery>,
) -> Response<RelayBody> {
    let completion = match admitted {
        Admitted::Ready(result) => result,
        Admitted::Pending(wait) if delivery.is_some_and(InputDelivery::self_released) => {
            let Some(result) = wait.release().await else {
                return unconfirmed_input_wait();
            };
            result
        }
        Admitted::Pending(_wait)
            if original.pane_dead && matches!(&original.intent, Intent::Output { .. }) =>
        {
            ended(&original, &original, started)
        }
        Admitted::Pending(wait) => {
            match await_pending(&admission, &original, wait, started).await {
                Observation::Complete(result) => result,
                Observation::Reply(reply) => return reply,
                Observation::Ended(current) => {
                    let result = ended(&original, &current, started);
                    return render(original, current, result, delivery);
                }
            }
        }
    };
    match admission.renew().await {
        Authorization::Granted(current) if same_session(&original, &current) => {
            if revoked(&original, &current) {
                let result = ended(&original, &current, started);
                return render(original, current, result, delivery);
            }
            render(original, current, completion, delivery)
        }
        Authorization::Granted(_) => changed(),
        Authorization::Reply(reply) => reply,
    }
}

async fn await_pending(
    admission: &Admission,
    original: &Grant,
    wait: Pending,
    started: Instant,
) -> Observation {
    let pending = wait.complete();
    tokio::pin!(pending);
    let period = match &original.intent {
        Intent::Signal { .. } => SIGNAL_RECHECK,
        Intent::Output { .. } => RECHECK,
    };
    let mut renew = interval_at(started + period, period);
    loop {
        tokio::select! {
            result = &mut pending => {
                return result.map_or_else(|| Observation::Reply(unavailable()), Observation::Complete);
            }
            _ = renew.tick() => {}
        }
        match admission.renew().await {
            Authorization::Reply(reply) => return Observation::Reply(reply),
            Authorization::Granted(current) if !same_session(original, &current) => {
                return Observation::Reply(changed());
            }
            Authorization::Granted(current) if revoked(original, &current) || current.pane_dead => {
                return Observation::Ended(current);
            }
            Authorization::Granted(_) => {}
        }
    }
}

fn render(
    original: Grant,
    current: Grant,
    result: Completion,
    delivery: Option<InputDelivery>,
) -> Response<RelayBody> {
    if delivery.is_some_and(|delivery| delivery.interrupted(&result.outcome)) {
        return failure(422, "OPERATION_FAILED", "The input write was accepted, but completion is unconfirmed after terminal interruption. Do not replay it.".to_owned());
    }
    let timed_out = result.outcome == Outcome::TimedOut;
    let aborted = result.outcome == Outcome::Aborted;
    let ended = aborted || result.outcome == Outcome::Ended;
    let mut wait = Object::default();
    match original.intent {
        Intent::Output { needle, .. } => {
            let snippet = match result.outcome {
                Outcome::Observed(Evidence::Output(text)) => Value::String(text),
                _ => Value::Null,
            };
            wait.set("match", Value::String(needle.into_units()));
            wait.set("matched", Value::Bool(!matches!(snippet, Value::Null)));
            wait.set("snippet", snippet);
        }
        Intent::Signal { until, .. } => {
            let signal = match result.outcome {
                Outcome::Observed(Evidence::Signal(signal)) => signal_label(signal),
                _ => Value::Null,
            };
            wait.set("signal", signal);
            wait.set(
                "until",
                Value::Array(until.into_iter().map(signal_label).collect()),
            );
        }
    }
    wait.set("timedOut", Value::Bool(timed_out));
    wait.set("immediate", Value::Bool(result.immediate));
    wait.set("ended", Value::Bool(ended));
    wait.set(
        "aborted",
        Value::Bool(aborted && !delivery.is_some_and(InputDelivery::self_released)),
    );
    wait.set("waitedMs", Value::Number(result.waited_ms as f64));
    wait.set(
        "timeoutMs",
        Value::Number(f64::from(original.wait.timeout_ms)),
    );
    let mut data = Object::default();
    if let Some(delivery) = delivery {
        data.set("delivered", Value::Bool(delivery.delivered));
        data.set("duplicate", Value::Bool(delivery.duplicate));
        data.set("workerDead", Value::Bool(delivery.worker_dead));
    } else {
        data.set(
            "sessionId",
            Value::String(original.wait.session.into_units()),
        );
    }
    data.set(
        "status",
        Value::String(current.status.encode_utf16().collect()),
    );
    data.set("limitPaused", Value::Bool(current.limit_paused));
    data.set("wait", Value::Object(wait));
    let mut reply = Object::default();
    reply.set("success", Value::Bool(true));
    reply.set("data", Value::Object(data));
    let mut body = String::new();
    js_json::stringify(&Value::Object(reply), &mut body);
    let mut reply = Response::new(
        Full::new(Bytes::from(body))
            .map_err(|never| match never {})
            .boxed_unsync(),
    );
    reply.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    reply.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    reply
}

fn signal_label(signal: Signal) -> Value {
    Value::String(signal.label().encode_utf16().collect())
}

fn changed() -> Response<RelayBody> {
    failure(409, "CONFLICT", "Terminal session was replaced".to_owned())
}

fn unconfirmed_input_wait() -> Response<RelayBody> {
    failure(
        422,
        "OPERATION_FAILED",
        "Input completion is unconfirmed. Check the session before sending anything again."
            .to_owned(),
    )
}

fn failure(status: u16, code: &'static str, error: String) -> Response<RelayBody> {
    let mut reply = json_reply(
        status,
        &json!({"success": false, "error": error, "errorCode": code}),
    )
    .map(|body| body.map_err(|never| match never {}).boxed_unsync());
    reply.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    reply
}
