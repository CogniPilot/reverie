//! Front pane workflow and custody of newly returned probe and timer identities.
#[cfg(test)]
mod tests;
use super::{Activity, SessionActivities, probe_replies};
use crate::{deadline::ScheduledPane, office_terminals::documents::Documents};
use reverie_contracts::terminal_lane_v1::{
    Refusal, Reply as TerminalReply, RequestId,
    document::Transfer,
    session_dialogs::Scheduled,
    session_pane::{Action, IdleStep, ProbePoll, ProbeResult, Reply, Request},
};
use std::sync::Mutex;

pub(in crate::office_terminals) enum Returned {
    None,
    Probe(u32),
    Shared(u32),
    Idle(u32),
}
pub(in crate::office_terminals) struct Custody {
    handle: RequestId,
    returned: Returned,
}
pub(in crate::office_terminals) type PaneDocuments = Documents<Custody>;

pub(in crate::office_terminals) fn answer(
    documents: &Mutex<PaneDocuments>,
    subjects: &Mutex<SessionActivities>,
    request: Transfer,
) -> Result<TerminalReply, Refusal> {
    let result =
        documents
            .lock()
            .map_err(|_| Refusal::UNAVAILABLE)?
            .read(request, |request: Request| {
                let mut subjects = subjects.lock().map_err(|_| Refusal::UNAVAILABLE)?;
                let creates_shared = matches!(request.action, Action::ShareProbe { .. });
                let reply = dispatch(subjects.subject(request.handle)?, request.action)?;
                let returned = match &reply {
                    Reply::Probe { id: Some(id) } => Returned::Probe(*id),
                    Reply::Shared { id: Some(id) } if creates_shared => Returned::Shared(*id),
                    Reply::Deadline { next: Some(next) } => Returned::Idle(next.id),
                    Reply::Step {
                        step:
                            Some(IdleStep {
                                next: Some(next), ..
                            }),
                    } => Returned::Idle(next.id),
                    _ => Returned::None,
                };
                Ok((
                    reply,
                    Custody {
                        handle: request.handle,
                        returned,
                    },
                ))
            });
    if let Some(custody) = result.abandoned {
        release(subjects, custody);
    }
    result
        .reply
        .map(|outcome| TerminalReply::SessionPane { outcome })
}

fn release(subjects: &Mutex<SessionActivities>, custody: Custody) {
    let Ok(mut subjects) = subjects.lock() else {
        return;
    };
    let Ok(subject) = subjects.subject(custody.handle) else {
        return;
    };
    match custody.returned {
        Returned::Probe(id) => {
            subject.pane.settle_probe(id);
        }
        Returned::Shared(id) => {
            settle(subject, id, ProbeResult::Unknown);
            subject.probes.release(id);
        }
        Returned::Idle(id) => subject.pane.release_idle(id),
        Returned::None => {}
    }
}

pub(in crate::office_terminals) async fn deadline(
    subjects: &Mutex<SessionActivities>,
    handle: RequestId,
    id: u32,
) -> Result<bool, Refusal> {
    let deadline = {
        let mut subjects = subjects.lock().map_err(|_| Refusal::UNAVAILABLE)?;
        subjects.subject(handle)?.pane.deadline(id)
    };
    match deadline {
        Some(deadline) => Ok(deadline.wait().await),
        None => Ok(false),
    }
}

pub(in crate::office_terminals) async fn probe(
    subjects: &Mutex<SessionActivities>,
    handle: RequestId,
    id: u32,
) -> Result<ProbePoll, Refusal> {
    let receiver = {
        let mut subjects = subjects.lock().map_err(|_| Refusal::UNAVAILABLE)?;
        subjects.subject(handle)?.probes.subscribe(id)
    };
    Ok(probe_replies::poll(receiver).await)
}

fn scheduled(deadline: ScheduledPane) -> Scheduled {
    Scheduled {
        id: deadline.id(),
        delay_ms: deadline.delay_ms(),
    }
}
fn step(step: crate::office_sessions::pane_activity::IdleStep) -> IdleStep {
    IdleStep {
        action: step.action,
        next: step.next.map(scheduled),
    }
}
fn settle(subject: &mut Activity, id: u32, result: ProbeResult) -> bool {
    if !subject.pane.settle_probe(id) {
        return false;
    }
    subject.probes.settle(id, result);
    true
}

fn share(subject: &mut Activity, id: u32) -> Result<Reply, Refusal> {
    if !subject.pane.share_probe(id) {
        return Ok(Reply::Shared { id: None });
    }
    if let Err(error) = subject.probes.start(id) {
        subject.pane.unshare_probe(id);
        return Err(error);
    }
    Ok(Reply::Shared { id: Some(id) })
}

fn dispatch(subject: &mut Activity, action: Action) -> Result<Reply, Refusal> {
    Ok(match action {
        Action::Snapshot => snapshot(subject),
        Action::NoteWorking => Reply::Changed {
            value: Some(subject.pane.note_working()),
        },
        Action::NoteIdle => {
            subject.pane.note_idle();
            Reply::Done
        }
        Action::ClearWatching => {
            subject.pane.clear_watching();
            Reply::Done
        }
        Action::BeginProbe { now } => Reply::Probe {
            id: subject.pane.begin_probe(now.value() as u64),
        },
        Action::ShareProbe { id } => return share(subject, id),
        Action::JoinProbe => Reply::Shared {
            id: subject.pane.join_probe(),
        },
        Action::CompleteProbe {
            id,
            working,
            watching,
        } => complete(subject, id, working, watching),
        Action::CancelProbe { id } => Reply::Settled {
            value: settle(subject, id, ProbeResult::Unknown),
        },
        Action::ResolveProbe {
            id,
            current,
            working,
        } => resolve(subject, id, current, working),
        Action::RejectProbe { id } => Reply::Settled {
            value: settle(subject, id, ProbeResult::Rejected),
        },
        Action::ReleaseProbeResult { id } => {
            subject.pane.settle_probe(id);
            subject.probes.release(id);
            Reply::Done
        }
        Action::ComposerSeen => Reply::Deadline {
            next: subject.pane.composer_seen().map(scheduled),
        },
        Action::Elapsed {
            id,
            last_activity_at,
            now,
        } => Reply::Step {
            step: subject
                .pane
                .elapsed(id, last_activity_at.value() as u64, now.value() as u64)
                .map(step),
        },
        Action::Observed(observation) => observed(subject, observation),
        Action::DiscardReads => {
            if let Some(id) = subject.pane.discard_reads() {
                subject.probes.settle(id, ProbeResult::Unknown);
            }
            Reply::Done
        }
        Action::FeedSubmitted { input, gap } => submitted(subject, &input, gap),
    })
}

fn submitted(subject: &mut Activity, input: &[u16], gap: bool) -> Reply {
    if gap {
        subject.submitted.missed_input();
    }
    Reply::Submitted {
        prompts: subject.submitted.feed(input),
    }
}

fn snapshot(subject: &Activity) -> Reply {
    Reply::Snapshot {
        working: subject.pane.working(),
        watching: subject.pane.watching().map(str::to_owned),
        probe_working: subject.pane.probe_working(),
        probe_in_flight: subject.pane.probe_in_flight(),
    }
}
fn complete(
    subject: &mut Activity,
    id: u32,
    working: Option<bool>,
    watching: Option<Vec<u16>>,
) -> Reply {
    Reply::Changed {
        value: subject.pane.complete_probe(
            id,
            working,
            watching.map(|units| String::from_utf16_lossy(&units)),
        ),
    }
}
fn resolve(subject: &mut Activity, id: u32, current: bool, working: Option<bool>) -> Reply {
    let result = if current {
        ProbeResult::Observed { working }
    } else {
        ProbeResult::Unknown
    };
    Reply::Settled {
        value: settle(subject, id, result),
    }
}
fn observed(
    subject: &mut Activity,
    observation: reverie_contracts::terminal_lane_v1::session_pane::Observation,
) -> Reply {
    Reply::Step {
        step: subject
            .pane
            .observed(
                observation.id,
                observation.current,
                observation.working,
                observation.last_activity_at.value() as u64,
                observation.now.value() as u64,
                observation.starting,
            )
            .map(step),
    }
}
