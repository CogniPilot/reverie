//! Literal waits over the same registered local-pane feed as the live terminal.
use super::stream::{LiveOutput, LivePane};
use super::{CHANGED, Office, Problem, Reply, form_arguments, route_id, session_id};
use crate::office_http::json_reply;
use hyper::{Method, Uri, header};
use reverie_contracts::terminal_api::{
    MAX_OUTPUT_MATCH_UNITS, TerminalOutputWait, TerminalOutputWaitResult, WAIT_HARD_MAX_MS,
    WAIT_MIN_MS, WAIT_OUTPUT_SUFFIX,
};
use reverie_core::session_waits::{
    Admission, Completion, Evidence, Limits, Outcome, Registry, Request,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::{
    sync::mpsc,
    time::{Instant, timeout_at},
};

const INVALID: Problem = Problem::new(
    400,
    "Expected a literal match and valid output wait options",
);
const REGEX: Problem = Problem::new(400, "regex is not supported. Use match for literal text");
const BUSY: Problem = Problem::new(429, "Office terminal observers are busy");
const UNAVAILABLE: Problem = Problem::new(503, "Office output wait is unavailable");
const HISTORY_UNITS: usize = 256 * 1024;
pub(super) const RESPONSE_GRACE: Duration = Duration::from_secs(10);

pub(super) struct Timing {
    default_ms: u32,
    max_ms: u32,
}

impl Timing {
    pub(super) fn installed() -> Self {
        let configured = |key: &str, fallback: u32| {
            std::env::var(key)
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .filter(|&value| value > 0)
                .unwrap_or(u64::from(fallback))
                .clamp(u64::from(WAIT_MIN_MS), u64::from(WAIT_HARD_MAX_MS)) as u32
        };
        let max_ms = configured("REVERIE_WAIT_MAX_MS", 600_000);
        let default_ms = configured("REVERIE_WAIT_DEFAULT_MS", 60_000).min(max_ms);
        Self { default_ms, max_ms }
    }

    pub(super) fn apply(&self, raw: Option<&str>) -> Result<u32, Problem> {
        let Some(raw) = raw else {
            return Ok(self.default_ms);
        };
        let value = raw.trim().parse::<f64>().map_err(|_| INVALID)?;
        if !value.is_finite() || value.fract() != 0.0 || value <= 0.0 {
            return Err(INVALID);
        }
        Ok((value as u32).clamp(WAIT_MIN_MS, self.max_ms))
    }
}

pub(in crate::office_http) struct WaitOutputRoute<'a> {
    id: &'a str,
    query: Option<&'a str>,
}

impl<'a> WaitOutputRoute<'a> {
    pub(in crate::office_http) fn at(method: &Method, uri: &'a Uri) -> Option<Self> {
        if method != Method::GET {
            return None;
        }
        Some(Self {
            id: route_id(uri, WAIT_OUTPUT_SUFFIX)?,
            query: uri.query(),
        })
    }
}

struct Options {
    literal: String,
    nocase: bool,
    history: bool,
    timeout_ms: u32,
}

impl Options {
    fn read(raw: Option<&str>, timing: &Timing) -> Result<Self, Problem> {
        let query = form_arguments(raw).ok_or(INVALID)?;
        if query.contains_key("regex") {
            return Err(REGEX);
        }
        let text = |key| {
            query
                .get(key)
                .map(|value: &Value| value.as_str().ok_or(INVALID))
                .transpose()
        };
        let literal = text("match")?
            .filter(|s| (1..=MAX_OUTPUT_MATCH_UNITS).contains(&s.encode_utf16().count()))
            .ok_or(INVALID)?
            .to_owned();
        let nocase = match text("nocase")? {
            None | Some("0" | "false") => false,
            Some("1" | "true") => true,
            _ => return Err(INVALID),
        };
        let history = match text("from")? {
            None | Some("now") => false,
            Some("buffer") => true,
            _ => return Err(INVALID),
        };
        Ok(Self {
            literal,
            nocase,
            history,
            timeout_ms: timing.apply(text("timeout")?)?,
        })
    }
}

impl Office {
    pub(in crate::office_http) async fn terminal_wait_output(
        self: &Arc<Self>,
        route: WaitOutputRoute<'_>,
        token: Option<&str>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        self.require_mux_owner(token).await?;
        let id = session_id(route.id)?;
        let options = Options::read(route.query, &self.terminals.wait_timing)?;
        let _permit = self
            .terminals
            .streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| BUSY)?;
        let budget = Duration::from_millis(u64::from(options.timeout_ms));
        let mut pane = self.open_live_pane(id.clone(), token).await?;
        let initial = if options.history {
            let bytes = pane.history().await?;
            let text: Vec<_> = String::from_utf8_lossy(&bytes).encode_utf16().collect();
            text[text.len().saturating_sub(HISTORY_UNITS)..].to_vec()
        } else {
            Vec::new()
        };
        let _ = long_response.try_send(budget + RESPONSE_GRACE);
        let result = wait(&mut pane, &id, &options, &initial).await?;
        let mut reply = json_reply(
            200,
            &json!({"success": true, "data": report(id, options, result)}),
        );
        reply.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
        Ok(reply)
    }
}

async fn wait(
    pane: &mut LivePane,
    id: &str,
    options: &Options,
    initial: &[u16],
) -> Result<Completion, Problem> {
    // Each admitted read has its own checked feed. The shared observer semaphore
    // limits live tmux clients across waits and the browser terminal.
    let mut registry = Registry::new(Limits {
        total: 1,
        owner: 1,
        session: 1,
    });
    let session: Vec<_> = id.encode_utf16().collect();
    let started = Instant::now();
    let request = Request {
        session: session.clone(),
        owner: None,
        timeout_ms: options.timeout_ms,
        started_ms: 0,
        aborted: false,
    };
    let admission = registry
        .output(
            request,
            options.literal.encode_utf16().collect(),
            options.nocase,
            initial,
        )
        .map_err(|_| UNAVAILABLE)?;
    let mut result = match admission {
        Admission::Ready(result) => result,
        Admission::Pending(waiter) => {
            observe(
                pane,
                &mut registry,
                &session,
                waiter,
                started,
                options.timeout_ms,
            )
            .await?
        }
    };
    let custody = pane.confirm_identity().await;
    if custody.is_err_and(|problem| problem.status == CHANGED.status) {
        result.outcome = Outcome::Ended;
        result.immediate = false;
        result.waited_ms = elapsed(started);
    } else {
        custody?;
    }
    Ok(result)
}

async fn observe(
    pane: &mut LivePane,
    registry: &mut Registry,
    session: &[u16],
    waiter: u32,
    started: Instant,
    timeout_ms: u32,
) -> Result<Completion, Problem> {
    let deadline = started + Duration::from_millis(u64::from(timeout_ms));
    let feed = read_until_match(pane, registry, session, started);
    match timeout_at(deadline, feed).await {
        Ok(Ok(Some(result))) => return Ok(result),
        Ok(Ok(None)) => {}
        Ok(Err(problem)) if problem.status == CHANGED.status => {}
        Ok(Err(problem)) => return Err(problem),
        Err(_) => {
            return registry
                .timeout(waiter, elapsed(started))
                .map(|value| value.result)
                .ok_or(UNAVAILABLE);
        }
    }
    registry
        .cancel_session(session, elapsed(started))
        .pop()
        .map(|value| value.result)
        .ok_or(UNAVAILABLE)
}

async fn read_until_match(
    pane: &mut LivePane,
    registry: &mut Registry,
    session: &[u16],
    started: Instant,
) -> Result<Option<Completion>, Problem> {
    let mut terminal = LiveOutput::default();
    while let Some(bytes) = pane.next().await? {
        if let Some(text) = terminal.text(&bytes)
            && let Some(completed) = registry
                .notify_output(session, &text, elapsed(started))
                .pop()
        {
            return Ok(Some(completed.result));
        }
    }
    Ok(None)
}

pub(super) fn elapsed(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

fn report(session_id: String, options: Options, result: Completion) -> TerminalOutputWait {
    let matched = matches!(result.outcome, Outcome::Observed(Evidence::Output(_)));
    let timed_out = result.outcome == Outcome::TimedOut;
    let ended = matches!(result.outcome, Outcome::Ended | Outcome::Aborted);
    let aborted = result.outcome == Outcome::Aborted;
    let snippet = match result.outcome {
        Outcome::Observed(Evidence::Output(text)) => Some(String::from_utf16_lossy(&text)),
        _ => None,
    };
    TerminalOutputWait {
        session_id,
        wait: TerminalOutputWaitResult {
            literal: options.literal,
            matched,
            snippet,
            timed_out,
            immediate: result.immediate,
            ended,
            aborted,
            waited_ms: result.waited_ms,
            timeout_ms: result.timeout_ms,
        },
    }
}
