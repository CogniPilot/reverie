//! Shared admission and settlement for session signal and output waits.
mod output;
#[cfg(test)]
mod tests;

use indexmap::{IndexMap, IndexSet};
pub(crate) use output::confirmed_text;
pub use output::normalize as normalize_output;
use output::{OutputMatch, Stream};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Signal {
    Idle,
    Working,
    Stop,
    Blocked,
    Exit,
}

impl Signal {
    pub const ALL: [Self; 5] = [
        Self::Idle,
        Self::Working,
        Self::Stop,
        Self::Blocked,
        Self::Exit,
    ];
    const DEFAULT: [Self; 3] = [Self::Stop, Self::Idle, Self::Exit];

    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Stop => "stop",
            Self::Blocked => "blocked",
            Self::Exit => "exit",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|signal| signal.label() == value)
    }

    fn hook(self) -> Option<HookSignal> {
        match self {
            Self::Stop => Some(HookSignal::Stop),
            Self::Blocked => Some(HookSignal::Blocked),
            Self::Idle | Self::Working | Self::Exit => None,
        }
    }

    fn hook_only(self) -> bool {
        self.hook().is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HookSignal {
    Stop,
    Blocked,
}

impl From<HookSignal> for Signal {
    fn from(signal: HookSignal) -> Self {
        match signal {
            HookSignal::Stop => Self::Stop,
            HookSignal::Blocked => Self::Blocked,
        }
    }
}

#[derive(Default)]
pub struct ParsedSignals {
    pub signals: Vec<Signal>,
    pub invalid: Vec<Vec<u16>>,
}

pub enum RejectedSignals {
    Invalid(Vec<Vec<u16>>),
    HooksUnavailable(Vec<Signal>),
}

impl ParsedSignals {
    pub fn parse<'a>(parts: impl IntoIterator<Item = &'a [u16]>) -> Self {
        let mut seen = IndexSet::new();
        let mut parsed = Self::default();
        for token in parts
            .into_iter()
            .flat_map(|part| part.split(|&unit| unit == 0x2c))
        {
            let text = crate::chat_message::lowercase(crate::chat_message::trim(token));
            if !text.is_empty() {
                seen.insert(text);
            }
        }
        for token in seen {
            match Signal::ALL
                .into_iter()
                .find(|signal| signal.label().encode_utf16().eq(token.iter().copied()))
            {
                Some(signal) => parsed.signals.push(signal),
                None => parsed.invalid.push(token),
            }
        }
        parsed
    }

    pub fn resolve(self, has_hooks: bool) -> Result<Vec<Signal>, RejectedSignals> {
        if !self.invalid.is_empty() {
            return Err(RejectedSignals::Invalid(self.invalid));
        }
        let supported = |signal: &Signal| has_hooks || !signal.hook_only();
        if self.signals.is_empty() {
            return Ok(Signal::DEFAULT.into_iter().filter(supported).collect());
        }
        let rejected: Vec<_> = self
            .signals
            .iter()
            .copied()
            .filter(|signal| !supported(signal))
            .collect();
        if rejected.is_empty() {
            Ok(self.signals)
        } else {
            Err(RejectedSignals::HooksUnavailable(rejected))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Signal,
    Output,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Evidence {
    Signal(Signal),
    Output(Vec<u16>),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Observed(Evidence),
    TimedOut,
    Ended,
    Aborted,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Completion {
    pub kind: Kind,
    pub outcome: Outcome,
    pub immediate: bool,
    pub waited_ms: u64,
    pub timeout_ms: u32,
}

pub struct Completed {
    pub id: u32,
    pub result: Completion,
}

pub enum Admission {
    Pending(u32),
    Ready(Completion),
}

pub struct Limits {
    pub total: usize,
    pub owner: usize,
    pub session: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capacity {
    Total(usize),
    Owner(usize),
    Session(usize),
}

pub struct Request {
    pub session: Vec<u16>,
    pub owner: Option<Vec<u16>>,
    pub timeout_ms: u32,
    pub started_ms: u64,
    pub aborted: bool,
}

enum Watch {
    Signal {
        until: Vec<Signal>,
        attachment: Option<u64>,
    },
    Output {
        matcher: OutputMatch,
        recording: Option<u64>,
    },
}

impl Watch {
    fn kind(&self) -> Kind {
        match self {
            Self::Signal { .. } => Kind::Signal,
            Self::Output { .. } => Kind::Output,
        }
    }
}

struct Waiter {
    request: Request,
    watch: Watch,
}

#[derive(Default)]
struct Session {
    waiters: IndexMap<u32, Waiter>,
    streams: HashMap<Option<u64>, Stream>,
}

impl Session {
    fn count(&self, kind: Kind) -> usize {
        self.waiters
            .values()
            .filter(|waiter| waiter.watch.kind() == kind)
            .count()
    }

    fn watches_recording(&self, recording: Option<u64>) -> bool {
        self.waiters.values().any(|waiter| {
            matches!(waiter.watch, Watch::Output { recording: source, .. } if source == recording)
        })
    }
}

pub struct Registry {
    limits: Limits,
    stopped: bool,
    next_id: u32,
    owners: HashMap<Vec<u16>, usize>,
    sessions: IndexMap<Vec<u16>, Session>,
    index: HashMap<u32, Vec<u16>>,
}

impl Registry {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            stopped: false,
            next_id: 0,
            owners: HashMap::new(),
            sessions: IndexMap::new(),
            index: HashMap::new(),
        }
    }

    pub fn count(&self, session: &[u16], kind: Kind) -> usize {
        self.sessions
            .get(session)
            .map_or(0, |session| session.count(kind))
    }

    pub fn session_count(&self, session: &[u16]) -> usize {
        self.sessions
            .get(session)
            .map_or(0, |session| session.waiters.len())
    }

    pub fn total_count(&self) -> usize {
        self.index.len()
    }

    pub fn owner_count(&self, owner: &[u16]) -> usize {
        self.owners.get(owner).copied().unwrap_or(0)
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    pub fn capacity(&self, session: &[u16], owner: Option<&[u16]>) -> Result<(), Capacity> {
        let limits = &self.limits;
        if self.total_count() >= limits.total {
            return Err(Capacity::Total(limits.total));
        }
        if owner.is_some_and(|owner| self.owner_count(owner) >= limits.owner) {
            return Err(Capacity::Owner(limits.owner));
        }
        if self.session_count(session) >= limits.session {
            return Err(Capacity::Session(limits.session));
        }
        Ok(())
    }

    pub fn signal(
        &mut self,
        request: Request,
        until: Vec<Signal>,
        current: Option<Signal>,
        fresh: bool,
    ) -> Result<Admission, Capacity> {
        self.signal_scoped(request, until, current, fresh, None)
    }

    pub fn signal_scoped(
        &mut self,
        request: Request,
        until: Vec<Signal>,
        current: Option<Signal>,
        fresh: bool,
        attachment: Option<u64>,
    ) -> Result<Admission, Capacity> {
        if let Some(outcome) = self.unavailable(&request) {
            return Ok(ready(Kind::Signal, outcome, request.timeout_ms));
        }
        if let Some(signal) = current.filter(|signal| !fresh && until.contains(signal)) {
            return Ok(ready(
                Kind::Signal,
                Outcome::Observed(Evidence::Signal(signal)),
                request.timeout_ms,
            ));
        }
        self.capacity(&request.session, request.owner.as_deref())?;
        self.register(request, Watch::Signal { until, attachment })
    }

    pub fn output(
        &mut self,
        request: Request,
        needle: Vec<u16>,
        nocase: bool,
        initial: &[u16],
    ) -> Result<Admission, Capacity> {
        self.output_scoped(request, needle, nocase, initial, None)
    }

    pub fn output_scoped(
        &mut self,
        request: Request,
        needle: Vec<u16>,
        nocase: bool,
        initial: &[u16],
        recording: Option<u64>,
    ) -> Result<Admission, Capacity> {
        if let Some(outcome) = self.unavailable(&request) {
            return Ok(ready(Kind::Output, outcome, request.timeout_ms));
        }
        self.capacity(&request.session, request.owner.as_deref())?;
        let mut matcher = OutputMatch::new(needle, nocase);
        if !initial.is_empty()
            && let Some(snippet) = matcher.observe(&output::normalize(initial))
        {
            return Ok(ready(
                Kind::Output,
                Outcome::Observed(Evidence::Output(snippet)),
                request.timeout_ms,
            ));
        }
        self.register(request, Watch::Output { matcher, recording })
    }

    pub fn notify_signal(
        &mut self,
        session: &[u16],
        signal: Signal,
        now_ms: u64,
    ) -> Vec<Completed> {
        match signal.hook() {
            Some(hook) => self.notify_hook(session, hook, None, now_ms),
            None => self.notify_matching_signal(session, signal, now_ms, |_| true),
        }
    }

    /// Attached sources can satisfy the same attachment and compatibility waits.
    /// A direct source can only satisfy compatibility waits.
    pub fn notify_hook(
        &mut self,
        session: &[u16],
        signal: HookSignal,
        attachment: Option<u64>,
        now_ms: u64,
    ) -> Vec<Completed> {
        self.notify_matching_signal(session, signal.into(), now_ms, |watch| {
            watch.is_none() || watch == attachment
        })
    }

    fn notify_matching_signal(
        &mut self,
        session: &[u16],
        signal: Signal,
        now_ms: u64,
        applies: impl Fn(Option<u64>) -> bool,
    ) -> Vec<Completed> {
        let Some(session) = self.sessions.get(session) else {
            return Vec::new();
        };
        let matches: Vec<_> = session
            .waiters
            .iter()
            .filter_map(|(&id, waiter)| {
                matches!(&waiter.watch, Watch::Signal { until, attachment }
                    if until.contains(&signal) && applies(*attachment))
                .then_some(id)
            })
            .collect();
        matches
            .into_iter()
            .filter_map(|id| self.finish(id, Outcome::Observed(Evidence::Signal(signal)), now_ms))
            .collect()
    }

    pub fn notify_output(&mut self, session: &[u16], chunk: &[u16], now_ms: u64) -> Vec<Completed> {
        self.notify_scoped_output(session, None, chunk, now_ms)
    }

    /// Scoped HTTP waits consume only the recording that supplied their history.
    pub fn notify_recorded_output(
        &mut self,
        session: &[u16],
        recording: u64,
        chunk: &[u16],
        now_ms: u64,
    ) -> Vec<Completed> {
        let mut completed = self.notify_scoped_output(session, Some(recording), chunk, now_ms);
        completed.extend(self.notify_output(session, chunk, now_ms));
        completed
    }

    fn notify_scoped_output(
        &mut self,
        session: &[u16],
        recording: Option<u64>,
        chunk: &[u16],
        now_ms: u64,
    ) -> Vec<Completed> {
        let Some(session) = self.sessions.get_mut(session) else {
            return Vec::new();
        };
        if !session.watches_recording(recording) {
            return Vec::new();
        }
        let text = session.streams.entry(recording).or_default().observe(chunk);
        if text.is_empty() {
            return Vec::new();
        }
        let matches: Vec<_> = session
            .waiters
            .iter_mut()
            .filter_map(|(&id, waiter)| {
                let Watch::Output {
                    matcher,
                    recording: source,
                } = &mut waiter.watch
                else {
                    return None;
                };
                if *source != recording {
                    return None;
                }
                matcher.observe(&text).map(|snippet| (id, snippet))
            })
            .collect();
        matches
            .into_iter()
            .filter_map(|(id, snippet)| {
                self.finish(id, Outcome::Observed(Evidence::Output(snippet)), now_ms)
            })
            .collect()
    }

    pub fn timeout(&mut self, id: u32, now_ms: u64) -> Option<Completed> {
        self.finish(id, Outcome::TimedOut, now_ms)
    }

    pub fn abort(&mut self, id: u32, now_ms: u64) -> Option<Completed> {
        self.finish(id, Outcome::Aborted, now_ms)
    }

    /// End one original wait after a pane exited or its registration was replaced.
    pub fn end_pane_wait(&mut self, id: u32, exited: bool, now_ms: u64) -> Option<Completed> {
        let session = self.sessions.get(self.index.get(&id)?)?;
        let watch = &session.waiters.get(&id)?.watch;
        let outcome = if exited
            && matches!(watch, Watch::Signal { until, .. } if until.contains(&Signal::Exit))
        {
            Outcome::Observed(Evidence::Signal(Signal::Exit))
        } else {
            Outcome::Ended
        };
        self.finish(id, outcome, now_ms)
    }

    pub fn cancel_session(&mut self, key: &[u16], now_ms: u64) -> Vec<Completed> {
        let Some(session) = self.sessions.get(key) else {
            return Vec::new();
        };
        let ids: Vec<_> = [Kind::Signal, Kind::Output]
            .into_iter()
            .flat_map(|kind| {
                session
                    .waiters
                    .iter()
                    .filter_map(move |(&id, waiter)| (waiter.watch.kind() == kind).then_some(id))
            })
            .collect();
        self.end(ids, now_ms)
    }

    /// A provider restart revokes its hook evidence. Lifecycle and output
    /// observers of the session still have a source after the restart.
    pub fn end_hook_waits(&mut self, key: &[u16], attachment: u64, now_ms: u64) -> Vec<Completed> {
        let Some(session) = self.sessions.get(key) else {
            return Vec::new();
        };
        let ids = session
            .waiters
            .iter()
            .filter_map(|(&id, waiter)| {
                matches!(
                    &waiter.watch,
                    Watch::Signal { until, attachment: Some(original) }
                        if *original == attachment && until.iter().any(|signal| signal.hook_only())
                )
                .then_some(id)
            })
            .collect();
        self.end(ids, now_ms)
    }

    pub fn stop(&mut self, now_ms: u64) -> Vec<Completed> {
        self.stopped = true;
        let keys: Vec<_> = self.sessions.keys().cloned().collect();
        keys.into_iter()
            .flat_map(|key| self.cancel_session(&key, now_ms))
            .collect()
    }

    fn end(&mut self, ids: Vec<u32>, now_ms: u64) -> Vec<Completed> {
        ids.into_iter()
            .filter_map(|id| self.finish(id, Outcome::Ended, now_ms))
            .collect()
    }

    fn unavailable(&self, request: &Request) -> Option<Outcome> {
        if request.aborted {
            return Some(Outcome::Aborted);
        }
        self.stopped.then_some(Outcome::Ended)
    }

    fn register(&mut self, request: Request, watch: Watch) -> Result<Admission, Capacity> {
        // A stale timer must never settle a newer waiter with the same ID.
        let id = self
            .next_id
            .checked_add(1)
            .ok_or(Capacity::Total(self.limits.total))?;
        self.next_id = id;
        if let Some(owner) = &request.owner {
            *self.owners.entry(owner.clone()).or_default() += 1;
        }
        self.index.insert(id, request.session.clone());
        self.sessions
            .entry(request.session.clone())
            .or_default()
            .waiters
            .insert(id, Waiter { request, watch });
        Ok(Admission::Pending(id))
    }

    fn finish(&mut self, id: u32, outcome: Outcome, now_ms: u64) -> Option<Completed> {
        let key = self.index.remove(&id)?;
        let session = self.sessions.get_mut(&key)?;
        let waiter = session.waiters.shift_remove(&id)?;
        if session.waiters.is_empty() {
            self.sessions.shift_remove(&key);
        } else if let Watch::Output { recording, .. } = &waiter.watch
            && !session.watches_recording(*recording)
        {
            session.streams.remove(recording);
        }
        if let Some(owner) = waiter.request.owner
            && let std::collections::hash_map::Entry::Occupied(mut slot) = self.owners.entry(owner)
        {
            *slot.get_mut() -= 1;
            if *slot.get() == 0 {
                slot.remove();
            }
        }
        Some(Completed {
            id,
            result: Completion {
                kind: waiter.watch.kind(),
                outcome,
                immediate: false,
                waited_ms: now_ms.saturating_sub(waiter.request.started_ms),
                timeout_ms: waiter.request.timeout_ms,
            },
        })
    }
}

fn ready(kind: Kind, outcome: Outcome, timeout_ms: u32) -> Admission {
    Admission::Ready(Completion {
        kind,
        immediate: matches!(outcome, Outcome::Observed(_)),
        outcome,
        waited_ms: 0,
        timeout_ms,
    })
}
