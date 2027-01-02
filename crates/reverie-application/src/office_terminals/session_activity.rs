//! Session observations live in the front, independent of the console's heap.
mod dialogs;
mod panes;
mod probe_replies;
pub(super) use dialogs::DialogDocuments;
pub(super) use dialogs::{answer as dialogs_answer, wait as wait_dialog};
pub(super) use panes::{
    PaneDocuments, answer as panes_answer, deadline as pane_deadline, probe as pane_probe,
};
use reverie_contracts::terminal_lane_v1::{
    Refusal, RequestId,
    session_activity::{Reply, Request},
};
use reverie_core::session_auto_name::SubmittedPromptTracker;
use reverie_core::session_clock::SessionClock;
use reverie_pane_activity::activity::ActivityTracker;
use std::{collections::HashMap, sync::Mutex};

struct Activity {
    clock: SessionClock,
    streak: ActivityTracker,
    dialog: crate::office_sessions::dialog_watch::DialogWatch,
    pane: crate::office_sessions::pane_activity::PaneOwner,
    probes: probe_replies::ProbeReplies,
    submitted: SubmittedPromptTracker,
}

#[derive(Default)]
pub(super) struct SessionActivities {
    highest: u64,
    sessions: HashMap<RequestId, Activity>,
}

pub(super) fn answer(
    owner: &Mutex<SessionActivities>,
    request: Request,
) -> Result<reverie_contracts::terminal_lane_v1::Reply, Refusal> {
    owner
        .lock()
        .map_err(|_| Refusal::UNAVAILABLE)
        .and_then(|mut owner| owner.read(request))
        .map(|outcome| reverie_contracts::terminal_lane_v1::Reply::SessionActivity { outcome })
}

impl SessionActivities {
    fn read(&mut self, request: Request) -> Result<Reply, Refusal> {
        match request {
            Request::Create {
                handle,
                now,
                restored,
            } => self.create(handle, now.value(), restored.map(|value| value.value())),
            Request::Release { handle } => {
                self.sessions.remove(&handle);
                Ok(Reply::Done)
            }
            Request::Read { handle } => {
                let clock = &self.subject(handle)?.clock;
                Ok(Reply::Snapshot {
                    observed_at: clock.observed_at().into(),
                    published_at: clock.published_at().into(),
                    output_at: clock.output_at().map(Into::into),
                })
            }
            Request::PaneState { handle } => self.pane_state(handle),
            Request::Activity {
                handle,
                now,
                explicit,
            } => {
                self.subject(handle)?
                    .clock
                    .record_activity(now.value(), explicit);
                Ok(Reply::Done)
            }
            Request::Output { handle, now } => {
                self.subject(handle)?.clock.record_output(now.value());
                Ok(Reply::Done)
            }
            Request::RecordStreak { handle, now } => {
                let subject = self.subject(handle)?;
                Ok(Reply::Flag {
                    value: subject.streak.record(now.value() as u64),
                })
            }
            Request::CanMarkWorking {
                handle,
                last_activity_at,
                now,
                working,
            } => {
                let subject = self.subject(handle)?;
                Ok(Reply::Flag {
                    value: subject.streak.can_mark_working(
                        last_activity_at.value() as u64,
                        now.value() as u64,
                        working,
                    ),
                })
            }
            Request::ClearStreak { handle } => {
                self.subject(handle)?.streak.clear();
                Ok(Reply::Done)
            }
        }
    }

    fn subject(&mut self, handle: RequestId) -> Result<&mut Activity, Refusal> {
        self.sessions.get_mut(&handle).ok_or(Refusal::INVALID)
    }
    fn pane_state(&mut self, handle: RequestId) -> Result<Reply, Refusal> {
        let pane = &self.subject(handle)?.pane;
        Ok(Reply::PaneState {
            working: pane.working(),
            probe_working: pane.probe_working(),
            probe_in_flight: pane.probe_in_flight(),
        })
    }

    fn create(
        &mut self,
        handle: RequestId,
        now: f64,
        restored: Option<f64>,
    ) -> Result<Reply, Refusal> {
        // One console owns this inherited lane. It issues monotonic identities before
        // sending Create, so an uncertain reply can still release the original handle.
        // The high-water mark prevents a released handle from ever naming a new subject.
        if handle.get() <= self.highest {
            return Err(Refusal::INVALID);
        }
        self.highest = handle.get();
        self.sessions.insert(
            handle,
            Activity {
                clock: SessionClock::new(now, restored),
                streak: ActivityTracker::default(),
                dialog: crate::office_sessions::dialog_watch::DialogWatch::default(),
                pane: crate::office_sessions::pane_activity::PaneOwner::default(),
                probes: probe_replies::ProbeReplies::default(),
                submitted: SubmittedPromptTracker::default(),
            },
        );
        Ok(Reply::Created)
    }
}

#[cfg(test)]
mod tests;
