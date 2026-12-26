//! Fresh hook-driven waits for confirmed local provider launches.
use super::registry::LiveRegistration;
use super::{
    Office, Problem, Reply, form_arguments,
    holds::{ProviderAuthority, Selection},
    route_id, session_id,
    wait_output::{RESPONSE_GRACE, Timing, elapsed},
};
use crate::office_http::{json_reply, read_json};
use hyper::{Method, Request, Uri, body::Incoming, header};
use reverie_contracts::terminal_api::{
    ProviderHookBinding, TerminalSignalWait, TerminalSignalWaitResult, WAIT_SIGNAL_SUFFIX,
};
use reverie_core::{
    provider_hooks::Admission as HookAdmission,
    session_waits::{
        Admission, Completion, Evidence, Kind, Limits, Outcome, ParsedSignals, Registry,
        Request as WaitRequest, Signal,
    },
};
use reverie_host::tmux_observation::{
    ProviderHookWitness, observe_provider_hooks, office_socket_name,
};
use reverie_store::{
    hook_secret::HookSecret, mux_metadata::SavedMuxSessions, terminal_holds::SavedTerminalHolds,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    sync::{OwnedSemaphorePermit, broadcast, mpsc, watch},
    time::{Instant, MissedTickBehavior, interval_at, timeout_at},
};
use zeroize::Zeroizing;

const RECHECK: Duration = Duration::from_secs(2);
const INVALID: Problem = Problem::new(
    400,
    "Expected until=stop or blocked and a valid wait timeout",
);
const INVALID_SESSION: Problem = Problem::new(400, "Invalid provider session");
const UNAVAILABLE: Problem = Problem::new(503, "Provider wait is unavailable");
const BUSY: Problem = Problem::new(429, "Office terminal observers are busy");
const NO_HOOKS: Problem = Problem::new(409, "This terminal has no confirmed local provider hooks");
const UNAUTHENTICATED: Problem = Problem::new(401, "Provider hook credential required");

pub(in crate::office_http) fn is_provider_hook(method: &Method, uri: &Uri) -> bool {
    method == Method::POST
        && uri.path() == reverie_contracts::office_hook::PATH
        && uri.query().is_none()
}

pub(super) struct Events(broadcast::Sender<Observed>);

impl Default for Events {
    fn default() -> Self {
        Self(broadcast::channel(64).0)
    }
}

#[derive(Clone, PartialEq)]
struct Target {
    session: String,
    binding: ProviderHookBinding,
    pane: LiveRegistration,
    owner: Option<Vec<u16>>,
    mode: Option<Vec<u16>>,
    authority: ProviderAuthority,
}

#[derive(Clone)]
struct Observed {
    target: Target,
    signal: Signal,
    received: Instant,
}

pub(super) struct ArmedWait {
    _permit: OwnedSemaphorePermit,
    target: Target,
    options: Options,
    receiver: broadcast::Receiver<Observed>,
}

#[derive(Clone)]
pub(super) struct Dispatch {
    target: Target,
    entered: watch::Sender<Option<Instant>>,
}

impl Dispatch {
    pub(super) async fn current(
        &self,
        office: &Office,
        pane: &LiveRegistration,
        token: Option<&str>,
    ) -> bool {
        self.target.pane == *pane
            && office
                .still_current(&self.target, token)
                .await
                .unwrap_or(false)
    }

    pub(super) fn enter(&self, authority: &ProviderAuthority) -> bool {
        if self.target.authority != *authority {
            return false;
        }
        self.entered.send_if_modified(|first| {
            if first.is_some() {
                return false;
            }
            *first = Some(Instant::now());
            true
        });
        true
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HookBody {
    event: String,
    session_id: String,
}

pub(in crate::office_http) struct WaitSignalRoute<'a> {
    id: &'a str,
    query: Option<&'a str>,
}

impl<'a> WaitSignalRoute<'a> {
    pub(in crate::office_http) fn at(method: &Method, uri: &'a Uri) -> Option<Self> {
        if method != Method::GET {
            return None;
        }
        Some(Self {
            id: route_id(uri, WAIT_SIGNAL_SUFFIX)?,
            query: uri.query(),
        })
    }
}

pub(super) struct Options {
    until: Vec<Signal>,
    timeout_ms: u32,
}

impl Options {
    fn read(office: &Office, raw: Option<&str>) -> Result<Self, Problem> {
        let query = form_arguments(raw).ok_or(INVALID)?;
        let timeout = query
            .get("timeout")
            .map(|value| value.as_str().ok_or(INVALID))
            .transpose()?;
        let timeout_ms = office.terminals.wait_timing.apply(timeout)?;
        Self::signals(query.get("until"), timeout_ms)
    }

    pub(super) fn from_submission(
        value: Option<&Value>,
        timeout: Option<u64>,
        timing: &Timing,
    ) -> Result<Option<Self>, Problem> {
        let signals = match value {
            None | Some(Value::Bool(false)) => return Ok(None),
            Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
            Some(Value::Array(items)) if items.is_empty() => return Ok(None),
            Some(Value::Bool(true)) => None,
            Some(value) => Some(value),
        };
        let timeout = timeout.map(|value| value.to_string());
        Self::signals(signals, timing.apply(timeout.as_deref())?).map(Some)
    }

    fn signals(value: Option<&Value>, timeout_ms: u32) -> Result<Self, Problem> {
        let mut until = match value {
            None => vec![Signal::Stop],
            Some(Value::String(text)) => parse_until(std::iter::once(text.as_str()))?,
            Some(Value::Array(parts)) => {
                let parts = parts
                    .iter()
                    .map(Value::as_str)
                    .collect::<Option<Vec<_>>>()
                    .ok_or(INVALID)?;
                parse_until(parts)?
            }
            _ => return Err(INVALID),
        };
        if until.is_empty() {
            until.push(Signal::Stop);
        }
        Ok(Self { until, timeout_ms })
    }
}

impl ArmedWait {
    pub(super) fn budget(&self) -> Duration {
        Duration::from_millis(u64::from(self.options.timeout_ms))
    }

    pub(super) fn for_dispatch(&self) -> (Dispatch, watch::Receiver<Option<Instant>>) {
        let (entered, start) = watch::channel(None);
        (
            Dispatch {
                target: self.target.clone(),
                entered,
            },
            start,
        )
    }

    pub(super) async fn after_dispatch(
        self,
        office: &Office,
        token: Option<&str>,
        mut start: watch::Receiver<Option<Instant>>,
    ) -> Result<TerminalSignalWait, Problem> {
        let Some(started) = start
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|time| *time)
        else {
            let completed = Completion {
                kind: Kind::Signal,
                outcome: Outcome::Ended,
                immediate: false,
                waited_ms: 0,
                timeout_ms: self.options.timeout_ms,
            };
            return Ok(report(self.target.session, self.options, completed));
        };
        self.resolve(office, token, started).await
    }

    async fn resolve(
        self,
        office: &Office,
        token: Option<&str>,
        started: Instant,
    ) -> Result<TerminalSignalWait, Problem> {
        let budget = self.budget();
        let Self {
            target,
            options,
            receiver,
            _permit,
        } = self;
        let result = office
            .await_provider_signal(&target, &options, token, receiver, started, budget)
            .await?;
        Ok(report(target.session, options, result))
    }
}

fn parse_until<'a>(parts: impl IntoIterator<Item = &'a str>) -> Result<Vec<Signal>, Problem> {
    let parts: Vec<Vec<u16>> = parts
        .into_iter()
        .map(|part| part.encode_utf16().collect())
        .collect();
    let signals = ParsedSignals::parse(parts.iter().map(Vec::as_slice));
    if !signals.invalid.is_empty()
        || signals
            .signals
            .iter()
            .any(|signal| !matches!(signal, Signal::Stop | Signal::Blocked))
    {
        return Err(INVALID);
    }
    Ok(signals.signals)
}

impl Office {
    pub(in crate::office_http) async fn provider_hook(
        &self,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let received = Instant::now();
        let _permit = self
            .terminals
            .requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| BUSY)?;
        let credential = self.site.hook_credential(request.headers())?;
        let generation = Zeroizing::new(credential.generation.to_owned());
        let secret = Zeroizing::new(credential.secret.to_owned());
        let accepted = self
            .reader
            .read_from(move |root| {
                HookSecret::read(root)
                    .map(|stored| stored.is_some_and(|stored| stored.matches(secret.as_bytes())))
                    .map_err(|_| ())
            })
            .await
            .unwrap_or(false);
        if !accepted {
            return Err(UNAUTHENTICATED);
        }
        let body: HookBody = read_json(request).await?;
        let outcome = json_reply(200, &json!({}));
        if body.session_id.is_empty()
            || body.session_id.len() > 512
            || body.session_id.contains(['/', '\\', '\0'])
        {
            return Err(INVALID_SESSION);
        }
        let Some(signal) = HookAdmission::Current.signal(&body.event, true) else {
            return Ok(outcome);
        };
        if let Some((target, witness)) = self.live_provider_hooks(&body.session_id).await?
            && witness.matches_generation(&generation)
        {
            let _ = self.terminals.provider_events.0.send(Observed {
                target,
                signal,
                received,
            });
        }
        Ok(outcome)
    }

    pub(in crate::office_http) async fn terminal_wait_signal(
        &self,
        route: WaitSignalRoute<'_>,
        token: Option<&str>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        let id = session_id(route.id)?;
        let options = Options::read(self, route.query)?;
        let armed = self.arm_provider_wait(&id, options, token).await?;
        let _ = long_response.try_send(armed.budget() + RESPONSE_GRACE);
        let completed = armed.resolve(self, token, Instant::now()).await?;
        let mut reply = json_reply(200, &json!({"success": true, "data": completed}));
        reply.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
        Ok(reply)
    }

    pub(super) async fn arm_provider_wait(
        &self,
        id: &str,
        options: Options,
        token: Option<&str>,
    ) -> Result<ArmedWait, Problem> {
        self.require_mux_owner(token).await?;
        let permit = self
            .terminals
            .streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| BUSY)?;
        let receiver = self.terminals.provider_events.0.subscribe();
        let (target, _) = self.live_provider_hooks(id).await?.ok_or(NO_HOOKS)?;
        self.require_mux_owner(token).await?;
        Ok(ArmedWait {
            _permit: permit,
            target,
            options,
            receiver,
        })
    }

    async fn live_provider_hooks(
        &self,
        session: &str,
    ) -> Result<Option<(Target, ProviderHookWitness)>, Problem> {
        let Some((selection, binding)) = self.provider_publication(session).await? else {
            return Ok(None);
        };
        let Some(pane) = selection.binding() else {
            return Ok(None);
        };
        let probe = self.pane_probe(session).await;
        let Some(witness) =
            observe_provider_hooks(&office_socket_name(), &pane.mux_name, pane.pid).await
        else {
            return Ok(None);
        };
        if witness.binding() != &binding {
            return Ok(None);
        }
        let Some((current, saved_binding)) = self.provider_publication(session).await? else {
            return Ok(None);
        };
        if current.binding() != Some(pane)
            || current.mode() != selection.mode()
            || saved_binding != binding
        {
            return Ok(None);
        }
        let mut registry = self.terminals.recovery.lock().await;
        let observation = Some((pane.clone(), witness.pane().clone()));
        let Some(Some(registered)) = registry.panes.finish(probe, observation) else {
            return Ok(None);
        };
        let Some(authority) = registry.provider_authority(session, &current, &registered) else {
            return Ok(None);
        };
        Ok(Some((
            Target {
                session: session.to_owned(),
                binding,
                pane: registered,
                owner: selection.owner().map(<[u16]>::to_vec),
                mode: selection.mode().map(<[u16]>::to_vec),
                authority,
            },
            witness,
        )))
    }

    async fn provider_publication(
        &self,
        session: &str,
    ) -> Result<Option<(Selection, ProviderHookBinding)>, Problem> {
        let id = session.to_owned();
        self.reader
            .read_from(move |root| {
                let Some((pane, binding)) =
                    SavedMuxSessions::read_provider_hooks(root, &id).map_err(|_| ())?
                else {
                    return Ok(None);
                };
                let Some(saved) = SavedTerminalHolds::read(root, &id).map_err(|_| ())? else {
                    return Ok(None);
                };
                Ok(Some((Selection::local(saved, || Some(pane)), binding)))
            })
            .await
            .map_err(|_| UNAVAILABLE)
    }

    async fn still_current(&self, target: &Target, token: Option<&str>) -> Result<bool, Problem> {
        let current = self.live_provider_hooks(&target.session).await?;
        self.require_mux_owner(token).await?;
        Ok(current.is_some_and(|(current, _)| current == *target))
    }

    async fn await_provider_signal(
        &self,
        target: &Target,
        options: &Options,
        token: Option<&str>,
        receiver: broadcast::Receiver<Observed>,
        started: Instant,
        budget: Duration,
    ) -> Result<Completion, Problem> {
        let mut registry = Registry::new(Limits {
            total: 1,
            owner: 1,
            session: 1,
        });
        let session: Vec<_> = target.session.encode_utf16().collect();
        let request = WaitRequest {
            session: session.clone(),
            owner: None,
            timeout_ms: options.timeout_ms,
            started_ms: 0,
            aborted: false,
        };
        let Admission::Pending(id) = registry
            .signal(request, options.until.clone(), None, true)
            .map_err(|_| UNAVAILABLE)?
        else {
            return Err(UNAVAILABLE);
        };
        let next = self.next_provider_signal(target, &options.until, token, receiver, started);
        let completion = match timeout_at(started + budget, next).await {
            Ok(Ok(Some(signal))) => registry
                .notify_signal(&session, signal, elapsed(started))
                .pop(),
            Ok(Ok(None)) => registry.cancel_session(&session, elapsed(started)).pop(),
            Ok(Err(problem)) => return Err(problem),
            Err(_) => registry.timeout(id, elapsed(started)),
        };
        self.require_mux_owner(token).await?;
        completion
            .map(|completed| completed.result)
            .ok_or(UNAVAILABLE)
    }

    async fn next_provider_signal(
        &self,
        target: &Target,
        until: &[Signal],
        token: Option<&str>,
        mut receiver: broadcast::Receiver<Observed>,
        started: Instant,
    ) -> Result<Option<Signal>, Problem> {
        let mut checks = interval_at(Instant::now() + RECHECK, RECHECK);
        checks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                observed = receiver.recv() => {
                    let observed = observed.map_err(|_| UNAVAILABLE)?;
                    if observed.received >= started
                        && &observed.target == target && until.contains(&observed.signal) {
                        return Ok(self.still_current(target, token).await?.then_some(observed.signal));
                    }
                }
                _ = checks.tick() => {
                    if !self.still_current(target, token).await? {
                        return Ok(None);
                    }
                }
            }
        }
    }
}

fn report(session_id: String, options: Options, completed: Completion) -> TerminalSignalWait {
    let signal = match completed.outcome {
        Outcome::Observed(Evidence::Signal(signal)) => Some(signal.label().to_owned()),
        _ => None,
    };
    TerminalSignalWait {
        session_id,
        wait: TerminalSignalWaitResult {
            signal,
            until: options
                .until
                .into_iter()
                .map(|signal| signal.label().to_owned())
                .collect(),
            timed_out: completed.outcome == Outcome::TimedOut,
            immediate: completed.immediate,
            ended: matches!(completed.outcome, Outcome::Ended | Outcome::Aborted),
            aborted: completed.outcome == Outcome::Aborted,
            waited_ms: completed.waited_ms,
            timeout_ms: completed.timeout_ms,
        },
    }
}
