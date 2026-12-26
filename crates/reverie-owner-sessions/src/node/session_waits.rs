//! Adapt console admission and cancellation to the timed Rust Office waits.
use napi::{
    Env, Result,
    bindgen_prelude::{Either, Either3, Null, PromiseRaw, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::waits::{Admitted, Waits};
use reverie_core::session_waits::{
    Capacity, Completion, Evidence, Kind, Limits, Outcome, ParsedSignals, RejectedSignals, Request,
    Signal, normalize_output,
};

#[napi]
pub struct OfficeSessionWaits {
    waits: Waits,
}

#[napi(object)]
pub struct OfficeWaitRequest {
    pub session: Utf16String,
    pub owner: Option<Utf16String>,
    pub timeout_ms: u32,
    pub aborted: bool,
}

#[napi(object)]
pub struct OfficeParsedWaitSignals {
    pub signals: Vec<String>,
    pub invalid: Vec<Utf16String>,
}

#[napi(object)]
pub struct OfficeWaitTargets {
    pub until: Vec<String>,
    pub invalid: Vec<Utf16String>,
    pub unsupported: Vec<String>,
}

#[napi]
pub fn office_parse_wait_signals(parts: Vec<Utf16String>) -> OfficeParsedWaitSignals {
    let parsed = ParsedSignals::parse(parts.iter().map(|part| &**part));
    OfficeParsedWaitSignals {
        signals: labels(parsed.signals),
        invalid: parsed.invalid.into_iter().map(Into::into).collect(),
    }
}

#[napi]
pub fn office_resolve_wait_signals(parts: Vec<Utf16String>, has_hooks: bool) -> OfficeWaitTargets {
    let mut targets = OfficeWaitTargets {
        until: Vec::new(),
        invalid: Vec::new(),
        unsupported: Vec::new(),
    };
    match ParsedSignals::parse(parts.iter().map(|part| &**part)).resolve(has_hooks) {
        Ok(until) => targets.until = labels(until),
        Err(RejectedSignals::Invalid(tokens)) => {
            targets.invalid = tokens.into_iter().map(Into::into).collect();
        }
        Err(RejectedSignals::HooksUnavailable(signals)) => targets.unsupported = labels(signals),
    }
    targets
}

#[napi]
pub fn office_normalize_terminal_match_text(text: Utf16String) -> Utf16String {
    normalize_output(&text).into()
}

fn labels(signals: Vec<Signal>) -> Vec<String> {
    signals
        .into_iter()
        .map(|signal| signal.label().to_owned())
        .collect()
}

impl From<OfficeWaitRequest> for Request {
    fn from(request: OfficeWaitRequest) -> Self {
        Self {
            session: request.session.to_vec(),
            owner: request.owner.map(|owner| owner.to_vec()),
            timeout_ms: request.timeout_ms,
            started_ms: 0,
            aborted: request.aborted,
        }
    }
}

#[napi(object)]
pub struct OfficeWaitLimit {
    pub scope: String,
    pub message: String,
}

impl From<Capacity> for OfficeWaitLimit {
    fn from(capacity: Capacity) -> Self {
        let (scope, suffix, limit) = match capacity {
            Capacity::Total(limit) => ("total", "", limit),
            Capacity::Owner(limit) => ("owner", " for this user", limit),
            Capacity::Session(limit) => ("session", " on this session", limit),
        };
        Self {
            scope: scope.to_owned(),
            message: format!("Too many concurrent waits{suffix} (scope: {scope}, max {limit})"),
        }
    }
}

#[napi(object)]
pub struct OfficeWaitResult {
    pub signal: Option<Either<String, Null>>,
    pub matched: Option<bool>,
    pub snippet: Option<Either<Utf16String, Null>>,
    pub timed_out: bool,
    pub immediate: bool,
    pub ended: bool,
    pub aborted: bool,
    pub waited_ms: f64,
    pub timeout_ms: u32,
}

impl From<Completion> for OfficeWaitResult {
    fn from(result: Completion) -> Self {
        let mut view = Self {
            signal: None,
            matched: None,
            snippet: None,
            timed_out: result.outcome == Outcome::TimedOut,
            immediate: result.immediate,
            ended: matches!(result.outcome, Outcome::Aborted | Outcome::Ended),
            aborted: result.outcome == Outcome::Aborted,
            waited_ms: result.waited_ms as f64,
            timeout_ms: result.timeout_ms,
        };
        match result.kind {
            Kind::Signal => {
                view.signal = Some(match result.outcome {
                    Outcome::Observed(Evidence::Signal(signal)) => Either::A(signal.label().into()),
                    _ => Either::B(Null),
                });
            }
            Kind::Output => {
                view.matched = Some(matches!(
                    result.outcome,
                    Outcome::Observed(Evidence::Output(_))
                ));
                view.snippet = Some(match result.outcome {
                    Outcome::Observed(Evidence::Output(text)) => Either::A(text.into()),
                    _ => Either::B(Null),
                });
            }
        }
        view
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficePendingWait<'env> {
    pub id: u32,
    pub result: PromiseRaw<'env, OfficeWaitResult>,
}

type WaitAdmission<'env> = Either3<OfficePendingWait<'env>, OfficeWaitResult, OfficeWaitLimit>;

#[napi]
impl OfficeSessionWaits {
    #[napi(constructor)]
    pub fn new(total: u32, owner: u32, session: u32) -> Self {
        Self {
            waits: Waits::new(Limits {
                total: total as usize,
                owner: owner as usize,
                session: session as usize,
            }),
        }
    }

    #[napi]
    pub fn capacity(
        &self,
        session: Utf16String,
        owner: Option<Utf16String>,
    ) -> Option<OfficeWaitLimit> {
        self.waits
            .capacity(&session, owner.as_deref())
            .err()
            .map(Into::into)
    }

    #[napi]
    pub fn signal_count(&self, session: Utf16String) -> u32 {
        self.waits.count(&session, Kind::Signal) as u32
    }

    #[napi]
    pub fn output_count(&self, session: Utf16String) -> u32 {
        self.waits.count(&session, Kind::Output) as u32
    }

    #[napi]
    pub fn session_count(&self, session: Utf16String) -> u32 {
        self.waits.session_count(&session) as u32
    }

    #[napi]
    pub fn total_count(&self) -> u32 {
        self.waits.total_count() as u32
    }

    #[napi]
    pub fn owner_count(&self, owner: Utf16String) -> u32 {
        self.waits.owner_count(&owner) as u32
    }

    #[napi(getter)]
    pub fn stopped(&self) -> bool {
        self.waits.stopped()
    }

    #[napi]
    pub fn wait_signal<'env>(
        &self,
        env: &'env Env,
        request: OfficeWaitRequest,
        until: Vec<String>,
        current: Option<String>,
        fresh: bool,
    ) -> Result<WaitAdmission<'env>> {
        let until = until
            .iter()
            .filter_map(|item| Signal::parse(item))
            .collect();
        let current = current.as_deref().and_then(Signal::parse);
        admission(
            env,
            self.waits.signal(request.into(), until, current, fresh),
        )
    }

    #[napi]
    pub fn wait_output<'env>(
        &self,
        env: &'env Env,
        request: OfficeWaitRequest,
        needle: Utf16String,
        nocase: bool,
        initial: Option<Utf16String>,
    ) -> Result<WaitAdmission<'env>> {
        let text = initial.as_deref().unwrap_or_default();
        admission(
            env,
            self.waits
                .output(request.into(), needle.to_vec(), nocase, text),
        )
    }

    #[napi]
    pub fn notify_signal(&self, session: Utf16String, signal: String) -> u32 {
        Signal::parse(&signal).map_or(0, |signal| self.waits.notify_signal(&session, signal)) as u32
    }

    #[napi]
    pub fn notify_output(&self, session: Utf16String, chunk: Utf16String) -> u32 {
        self.waits.notify_output(&session, &chunk) as u32
    }

    #[napi]
    pub fn abort(&self, id: u32) {
        self.waits.abort(id);
    }

    #[napi]
    pub fn cancel_session(&self, session: Utf16String) -> u32 {
        self.waits.cancel_session(&session) as u32
    }

    #[napi]
    pub fn end_session(&self, session: Utf16String) -> u32 {
        self.waits.end_session(&session) as u32
    }

    #[napi]
    pub fn end_pane_waits(&self, ids: Vec<u32>, exited: bool) -> u32 {
        self.waits.end_pane_waits(&ids, exited) as u32
    }

    #[napi]
    pub fn stop(&self) -> u32 {
        self.waits.stop() as u32
    }
}

fn admission(
    env: &Env,
    result: std::result::Result<Admitted, Capacity>,
) -> Result<WaitAdmission<'_>> {
    Ok(match result {
        Ok(Admitted::Pending(wait)) => Either3::A(OfficePendingWait {
            id: wait.id(),
            result: env.spawn_future(async move {
                wait.complete().await.map(Into::into).ok_or_else(|| {
                    napi::Error::from_reason("The Office wait ended without a result")
                })
            })?,
        }),
        Ok(Admitted::Ready(result)) => Either3::B(result.into()),
        Err(capacity) => Either3::C(capacity.into()),
    })
}
