//! Paired admission and delivery over the terminal lanes.
use super::recordings::Recordings;
use crate::office_sessions::waits::{Admitted, Waits};
#[cfg(target_os = "linux")]
use reverie_contracts::terminal_lane_v1::RequestId;
use reverie_contracts::terminal_lane_v1::{
    MAX_WAIT_REPLIES, RecordingPart, Refusal, Reply, WaitHistory, WaitLimits, WaitRead, WaitReply,
    WaitRequest,
};
use reverie_core::session_waits::{Completion, Kind, Limits, Request};
#[cfg(target_os = "linux")]
use reverie_core::session_waits::{HookSignal, Signal};
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use tokio::{runtime::Handle, sync::oneshot, time::Instant};

const MAX_UNCLAIMED: usize = 2 * MAX_WAIT_REPLIES as usize;
const CLAIM_GRACE: Duration = Duration::from_secs(30);
const MAX_WAIT_MS: u32 = 3_600_000;
const MAX_HISTORY_UNITS: u32 = 8 * 1024 * 1024;

pub(super) struct WaitLane {
    runtime: Option<Handle>,
    configured: OnceLock<(WaitLimits, Waits)>,
    unclaimed: Mutex<HashMap<u32, Ticket>>,
    output: Mutex<Option<Output>>,
}

struct Ticket {
    result: oneshot::Receiver<Option<Completion>>,
    until: Instant,
}

struct Output {
    session: Vec<u16>,
    units: Vec<u16>,
    total: usize,
}

impl WaitLane {
    #[cfg(target_os = "linux")]
    pub(super) fn admit_http_signal(
        &self,
        wait: WaitRequest,
        until: Vec<Signal>,
        current: Option<Signal>,
        fresh: bool,
        attachment: Option<RequestId>,
    ) -> Result<Result<Admitted, reverie_core::session_waits::Capacity>, Refusal> {
        if until.is_empty() || until.len() > Signal::ALL.len() {
            return Err(Refusal::INVALID);
        }
        let request = core_request(wait)?;
        let owner = self.owner()?;
        Ok(match attachment {
            Some(attachment) => {
                owner.signal_attached(request, until, current, fresh, attachment.get())
            }
            None => owner.signal(request, until, current, fresh),
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn arm_http_wait(
        &self,
        mut admitted: Result<Admitted, reverie_core::session_waits::Capacity>,
    ) -> Result<Result<Admitted, reverie_core::session_waits::Capacity>, Refusal> {
        if let Ok(Admitted::Pending(wait)) = &mut admitted {
            wait.arm_before_handoff(self.runtime.as_ref().ok_or(Refusal::UNAVAILABLE)?);
        }
        Ok(admitted)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn fence_hooks(&self, session: &[u16], attachment: u64) {
        if let Ok(waits) = self.owner() {
            waits.fence_hooks(session, attachment);
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn notify_attached_hook(
        &self,
        session: &[u16],
        signal: HookSignal,
        attachment: u64,
    ) {
        if let Ok(waits) = self.owner() {
            waits.notify_hook(session, signal, Some(attachment));
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn admit_recorded_output(
        &self,
        wait: WaitRequest,
        needle: RecordingPart,
        nocase: bool,
        history: WaitHistory,
        recordings: &Recordings,
    ) -> Result<Result<Admitted, reverie_core::session_waits::Capacity>, Refusal> {
        output(
            self.owner()?,
            core_request(wait)?,
            needle,
            nocase,
            Some(history),
            recordings,
        )
    }

    pub(super) fn new() -> Self {
        Self {
            runtime: Handle::try_current().ok(),
            configured: OnceLock::new(),
            unclaimed: Mutex::default(),
            output: Mutex::default(),
        }
    }

    pub(super) fn read(
        &self,
        request: WaitRead,
        recordings: &Recordings,
    ) -> Result<Reply, Refusal> {
        let outcome = self.run(request, recordings)?;
        Ok(Reply::Wait { outcome })
    }

    fn run(&self, request: WaitRead, recordings: &Recordings) -> Result<WaitReply, Refusal> {
        if let WaitRead::Configure { limits } = request {
            return self.configure(limits);
        }
        let waits = self.owner()?;
        Ok(match request {
            WaitRead::Configure { .. } => return Err(Refusal::INVALID),
            WaitRead::Capacity { session, owner } => {
                let owner = owner.map(RecordingPart::into_units);
                waits
                    .capacity(&session.into_units(), owner.as_deref())
                    .map_or_else(WaitReply::from, |()| WaitReply::Done)
            }
            WaitRead::Counts { session, owner } => counts(waits, session, owner),
            WaitRead::Signal {
                wait,
                until,
                current,
                fresh,
            } => self.admit(wait, |request| {
                Ok(waits.signal(request, until, current, fresh))
            })?,
            WaitRead::Output {
                wait,
                needle,
                nocase,
                history,
            } => self.admit(wait, |request| {
                output(waits, request, needle, nocase, history, recordings)
            })?,
            WaitRead::NotifySignal { session, signal } => WaitReply::Count {
                settled: waits.notify_signal(&session.into_units(), signal),
            },
            WaitRead::NotifyOutput {
                session,
                chunk,
                offset,
                total,
            } => self.notify_output(
                waits,
                session.into_units(),
                chunk.into_units(),
                offset,
                total,
            )?,
            WaitRead::CancelSession { session, exit } => {
                let session = session.into_units();
                WaitReply::Count {
                    settled: if exit {
                        waits.end_session(&session)
                    } else {
                        waits.cancel_session(&session)
                    },
                }
            }
            WaitRead::Abort { token } => {
                waits.abort(token);
                WaitReply::Done
            }
            WaitRead::EndPane { tokens, exited } => WaitReply::Count {
                settled: waits.end_pane_waits(&tokens, exited),
            },
            WaitRead::Stop => WaitReply::Count {
                settled: waits.stop(),
            },
        })
    }

    fn configure(&self, limits: WaitLimits) -> Result<WaitReply, Refusal> {
        if self.runtime.is_none()
            || !(1..=MAX_WAIT_REPLIES).contains(&limits.total)
            || !(1..=MAX_WAIT_REPLIES).contains(&limits.owner)
            || !(1..=256).contains(&limits.session)
        {
            return Err(Refusal::INVALID);
        }
        let (original, _) = self.configured.get_or_init(|| {
            (
                limits,
                Waits::new(Limits {
                    total: usize::from(limits.total),
                    owner: usize::from(limits.owner),
                    session: usize::from(limits.session),
                }),
            )
        });
        if *original != limits {
            return Err(Refusal::REPLACED);
        }
        Ok(WaitReply::Done)
    }

    fn owner(&self) -> Result<&Waits, Refusal> {
        self.configured
            .get()
            .map(|(_, waits)| waits)
            .ok_or(Refusal::UNAVAILABLE)
    }

    fn tickets(&self) -> MutexGuard<'_, HashMap<u32, Ticket>> {
        self.unclaimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn admit(
        &self,
        wait: WaitRequest,
        register: impl FnOnce(
            Request,
        ) -> Result<
            Result<Admitted, reverie_core::session_waits::Capacity>,
            Refusal,
        >,
    ) -> Result<WaitReply, Refusal> {
        let runtime = self.runtime.as_ref().ok_or(Refusal::UNAVAILABLE)?;
        let now = Instant::now();
        let until = now + Duration::from_millis(u64::from(wait.timeout_ms)) + CLAIM_GRACE;
        let request = core_request(wait)?;
        let mut tickets = self.tickets();
        tickets.retain(|_, ticket| ticket.until > now);
        if tickets.len() >= MAX_UNCLAIMED {
            return Err(Refusal::BUSY);
        }
        let admission = register(request)?;
        match admission {
            Err(capacity) => Ok(capacity.into()),
            Ok(Admitted::Ready(result)) => ready(result),
            Ok(Admitted::Pending(wait)) => {
                let token = wait.id();
                let (sender, result) = oneshot::channel();
                tickets.insert(token, Ticket { result, until });
                // The timer runs even when the console cannot claim the completion yet.
                runtime.spawn(async move {
                    let _ = sender.send(wait.complete().await);
                });
                Ok(WaitReply::Pending { token })
            }
        }
    }

    pub(super) async fn complete(&self, token: u32) -> Result<Reply, Refusal> {
        let ticket = self.tickets().remove(&token).ok_or(Refusal::REPLACED)?;
        let result = ticket
            .result
            .await
            .ok()
            .flatten()
            .ok_or(Refusal::UNAVAILABLE)?;
        Ok(Reply::Wait {
            outcome: ready(result)?,
        })
    }

    pub(super) fn stop(&self) {
        if let Ok(waits) = self.owner() {
            waits.stop();
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn watching_output(&self, session: &[u16]) -> bool {
        self.owner()
            .is_ok_and(|waits| waits.count(session, Kind::Output) != 0)
    }

    pub(super) fn observe_recording(&self, session: &[u16], recording: u64, units: &[u16]) {
        if let Ok(waits) = self.owner() {
            waits.notify_recorded_output(session, recording, units);
        }
    }

    fn notify_output(
        &self,
        waits: &Waits,
        session: Vec<u16>,
        units: Vec<u16>,
        offset: u32,
        total: u32,
    ) -> Result<WaitReply, Refusal> {
        if total > MAX_HISTORY_UNITS {
            return Err(Refusal::INVALID);
        }
        let (offset, total) = (offset as usize, total as usize);
        let mut pending = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        let mut output = if offset == 0 {
            pending.take();
            Output {
                session: session.clone(),
                units: Vec::new(),
                total,
            }
        } else {
            pending.take().ok_or(Refusal::REPLACED)?
        };
        if output.session != session
            || output.total != total
            || output.units.len() != offset
            || offset + units.len() > total
        {
            return Err(Refusal::INVALID);
        }
        output.units.extend(units);
        if output.units.len() != total {
            *pending = Some(output);
            return Ok(WaitReply::Count { settled: 0 });
        }
        drop(pending);
        Ok(WaitReply::Count {
            settled: waits.notify_output(&output.session, &output.units),
        })
    }
}

fn core_request(wait: WaitRequest) -> Result<Request, Refusal> {
    if wait.timeout_ms > MAX_WAIT_MS {
        return Err(Refusal::INVALID);
    }
    Ok(Request {
        session: wait.session.into_units(),
        owner: wait.owner.map(RecordingPart::into_units),
        timeout_ms: wait.timeout_ms,
        started_ms: 0,
        aborted: wait.aborted,
    })
}

fn ready(result: Completion) -> Result<WaitReply, Refusal> {
    Ok(WaitReply::Ready {
        result: result.try_into()?,
    })
}

fn counts(
    waits: &Waits,
    session: Option<RecordingPart>,
    owner: Option<RecordingPart>,
) -> WaitReply {
    let session = session.map(RecordingPart::into_units);
    let (signal, output) = session.as_deref().map_or((0, 0), |id| {
        (waits.count(id, Kind::Signal), waits.count(id, Kind::Output))
    });
    WaitReply::Counts {
        signal,
        output,
        owner: owner.map_or(0, |owner| waits.owner_count(&owner.into_units())),
        total: waits.total_count(),
        stopped: waits.stopped(),
    }
}

fn output(
    waits: &Waits,
    request: Request,
    needle: RecordingPart,
    nocase: bool,
    history: Option<WaitHistory>,
    recordings: &Recordings,
) -> Result<Result<Admitted, reverie_core::session_waits::Capacity>, Refusal> {
    let units = needle.into_units();
    if !(1..=200).contains(&units.len()) {
        return Err(Refusal::INVALID);
    }
    if let Err(capacity) = waits.capacity(&request.session, request.owner.as_deref()) {
        return Ok(Err(capacity));
    }
    match history {
        Some(history) if history.units <= MAX_HISTORY_UNITS => {
            let session = request.session.clone();
            recordings.with_output_tail(
                history.recording,
                &session,
                history.units as usize,
                |initial| {
                    waits.output_scoped(
                        request,
                        units,
                        nocase,
                        initial,
                        Some(history.recording.get()),
                    )
                },
            )
        }
        None => Ok(waits.output(request, units, nocase, &[])),
        _ => Err(Refusal::INVALID),
    }
}
