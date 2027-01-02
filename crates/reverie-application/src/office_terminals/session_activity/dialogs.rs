//! Dialog effects and result custody for the existing session-activity subject.
use super::SessionActivities;
use crate::{
    office_sessions::dialog_watch::{DialogWatch, ScheduledDialog},
    office_terminals::documents::Documents,
};
use reverie_contracts::terminal_lane_v1::{
    Refusal, Reply as TerminalReply, RequestId,
    document::Transfer,
    session_dialogs::{Action, Poll, Reply, Request, Scheduled},
};
use std::sync::Mutex;

pub(in crate::office_terminals) struct Custody {
    handle: RequestId,
    timer: Option<u32>,
    capture: Option<u32>,
}
pub(in crate::office_terminals) type DialogDocuments = Documents<Custody>;

pub(in crate::office_terminals) fn answer(
    documents: &Mutex<DialogDocuments>,
    subjects: &Mutex<SessionActivities>,
    request: Transfer,
) -> Result<TerminalReply, Refusal> {
    let result =
        documents
            .lock()
            .map_err(|_| Refusal::UNAVAILABLE)?
            .read(request, |request: Request| {
                let mut subjects = subjects.lock().map_err(|_| Refusal::UNAVAILABLE)?;
                let reply = dispatch(
                    &mut subjects.subject(request.handle)?.dialog,
                    request.action,
                );
                let (timer, capture) = match &reply {
                    Reply::Scheduled { next } => (next.as_ref().map(|next| next.id), None),
                    Reply::Polled { poll: Some(poll) } => {
                        (poll.next.as_ref().map(|next| next.id), poll.capture)
                    }
                    Reply::Capture { id } => (None, *id),
                    _ => (None, None),
                };
                Ok((
                    reply,
                    Custody {
                        handle: request.handle,
                        timer,
                        capture,
                    },
                ))
            });
    if let Some(custody) = result.abandoned {
        release(subjects, custody);
    }
    result
        .reply
        .map(|outcome| TerminalReply::SessionDialogs { outcome })
}

fn release(subjects: &Mutex<SessionActivities>, custody: Custody) {
    let Ok(mut subjects) = subjects.lock() else {
        return;
    };
    let Ok(subject) = subjects.subject(custody.handle) else {
        return;
    };
    subject
        .dialog
        .release_unreceived(custody.timer, custody.capture);
}

pub(in crate::office_terminals) async fn wait(
    subjects: &Mutex<SessionActivities>,
    handle: RequestId,
    id: u32,
) -> Result<bool, Refusal> {
    let deadline = {
        let mut subjects = subjects.lock().map_err(|_| Refusal::UNAVAILABLE)?;
        subjects.subject(handle)?.dialog.deadline(id)
    };
    match deadline {
        Some(deadline) => Ok(deadline.wait().await),
        None => Ok(false),
    }
}

fn scheduled(deadline: ScheduledDialog) -> Scheduled {
    Scheduled {
        id: deadline.id(),
        delay_ms: deadline.delay_ms(),
    }
}

fn dispatch(subject: &mut DialogWatch, action: Action) -> Reply {
    match action {
        Action::Footer => Reply::Footer {
            units: subject.footer().map(<[u16]>::to_vec),
        },
        Action::ScheduleScan => Reply::Scheduled {
            next: subject.schedule_scan().map(scheduled),
        },
        Action::ScheduleAfterInput => Reply::Scheduled {
            next: subject.schedule_after_input().map(scheduled),
        },
        Action::Poll { id, working } => Reply::Polled {
            poll: subject.poll(id, working).map(|poll| Poll {
                next: poll.next.map(scheduled),
                capture: poll.capture,
            }),
        },
        Action::BeginCapture => Reply::Capture {
            id: subject.begin_capture(),
        },
        Action::CompleteCapture {
            id,
            screen,
            working,
        } => Reply::Changed {
            value: subject.complete_capture(id, screen.as_deref(), working),
        },
        Action::NoteWorking => Reply::Changed {
            value: subject.note_working(),
        },
        Action::DiscardCapture => {
            subject.discard_capture();
            Reply::Done
        }
        Action::Stop => {
            subject.stop();
            Reply::Done
        }
    }
}
