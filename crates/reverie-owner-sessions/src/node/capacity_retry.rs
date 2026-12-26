//! Capacity recovery deadlines and key admission for one Office session.
use super::OfficePaneDeadline;
use napi_derive::napi;
use reverie_pane_activity::capacity::{
    CAPACITY_CHECK_DELAY_MS, CAPACITY_RETRY_PROMPT, CapacityEvent, CapacityRetry, CapacityView,
    Fire, capacity_stall_line,
};
use tokio::sync::watch;

#[napi]
pub fn office_capacity_stall_line(screen: Option<String>, glyph: String) -> Option<String> {
    capacity_stall_line(screen.as_deref(), &glyph)
}

#[napi(object)]
pub struct OfficeCapacityObservation {
    pub stopped: bool,
    pub working: bool,
    pub screen: Option<String>,
    pub glyph: String,
}

impl OfficeCapacityObservation {
    fn view(&self) -> CapacityView<'_> {
        CapacityView {
            stopped: self.stopped,
            working: self.working,
            screen: self.screen.as_deref(),
            glyph: &self.glyph,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeCapacitySchedule {
    pub line: String,
    pub attempt: u32,
    pub deadline: Option<OfficePaneDeadline>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeCapacityAttempt {
    pub id: u32,
    pub attempt: u32,
    pub prompt: String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeCapacitySettlement {
    pub retried: bool,
    pub recheck: bool,
}

#[napi]
pub struct OfficeCapacityRetry {
    policy: CapacityRetry,
    next_id: u32,
    check: Option<Armed>,
    retry: Option<Armed>,
    pending: Option<Pending>,
    stopped: bool,
}

struct Armed {
    id: u32,
    _cancel: watch::Sender<()>,
}

struct Pending {
    id: u32,
    attempt: usize,
    canceled: bool,
}

#[napi]
impl OfficeCapacityRetry {
    #[napi(constructor)]
    pub fn new(delays: Option<Vec<u32>>) -> Self {
        Self {
            policy: delays.map_or_else(CapacityRetry::default, |delays| {
                CapacityRetry::new(delays.into_iter().map(u64::from).collect())
            }),
            next_id: 0,
            check: None,
            retry: None,
            pending: None,
            stopped: false,
        }
    }

    #[napi]
    pub fn pause(&mut self) -> f64 {
        if let Some(pending) = &mut self.pending {
            pending.canceled = true;
        }
        self.policy.pause() as f64
    }

    #[napi]
    pub fn release(&mut self, hold: f64) -> bool {
        self.policy.release(hold as u64) && !self.stopped
    }

    #[napi]
    pub fn note_output(&mut self, text: String) -> Option<OfficePaneDeadline> {
        if self.stopped || !self.policy.note_output(&text) {
            return None;
        }
        let (armed, deadline) = arm(&mut self.next_id, CAPACITY_CHECK_DELAY_MS)?;
        self.check = Some(armed);
        Some(deadline)
    }

    #[napi]
    pub fn can_observe(
        &self,
        stopped: bool,
        working: bool,
        firing: bool,
        timer: Option<u32>,
    ) -> bool {
        let armed = if firing { &self.retry } else { &self.check };
        timer.is_none_or(|id| armed.as_ref().is_some_and(|armed| armed.id == id))
            && self.pending.is_none()
            && self
                .policy
                .can_observe(stopped || self.stopped, working, firing)
    }

    #[napi]
    pub fn check(
        &mut self,
        observation: OfficeCapacityObservation,
        timer: Option<u32>,
    ) -> Option<OfficeCapacitySchedule> {
        let mut view = observation.view();
        view.stopped |= self.stopped || self.pending.is_some();
        match if let Some(id) = timer {
            if self.check.as_ref()?.id != id {
                return None;
            }
            self.check = None;
            self.policy.check_due(&view)
        } else {
            self.policy.check(&view)
        }? {
            CapacityEvent::Scheduled {
                attempt,
                delay_ms,
                line,
            } => {
                let (armed, deadline) = arm(&mut self.next_id, delay_ms)?;
                self.retry = Some(armed);
                Some(OfficeCapacitySchedule {
                    line,
                    attempt: attempt as u32,
                    deadline: Some(deadline),
                })
            }
            CapacityEvent::GaveUp { attempts, line } => Some(OfficeCapacitySchedule {
                line,
                attempt: attempts as u32,
                deadline: None,
            }),
            CapacityEvent::Retried { .. } => None,
        }
    }

    #[napi]
    pub fn fire(
        &mut self,
        observation: OfficeCapacityObservation,
        id: u32,
    ) -> Option<OfficeCapacityAttempt> {
        if self.retry.as_ref()?.id != id {
            return None;
        }
        self.retry = None;
        let mut view = observation.view();
        view.stopped |= self.stopped || self.pending.is_some();
        let Fire::Send { attempt } = self.policy.fire(&view) else {
            return None;
        };
        self.pending = Some(Pending {
            id,
            attempt,
            canceled: false,
        });
        Some(OfficeCapacityAttempt {
            id,
            attempt: attempt as u32,
            prompt: CAPACITY_RETRY_PROMPT.to_owned(),
        })
    }

    #[napi]
    pub fn attempt_current(&self, id: u32) -> bool {
        !self.stopped
            && self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.id == id && !pending.canceled)
    }

    #[napi]
    pub fn finish_attempt(&mut self, id: u32, written: bool) -> Option<OfficeCapacitySettlement> {
        let pending = self.pending.take_if(|pending| pending.id == id)?;
        Some(OfficeCapacitySettlement {
            retried: self.policy.sent(pending.attempt, written).is_some(),
            recheck: pending.canceled && !written && !self.policy.paused(),
        })
    }

    #[napi]
    pub fn limit(&self) -> u32 {
        self.policy.limit() as u32
    }

    #[napi]
    pub fn destroy(&mut self) {
        self.stopped = true;
        self.check = None;
        self.retry = None;
        self.pending = None;
        self.policy.destroy();
    }
}

fn arm(next_id: &mut u32, delay_ms: u64) -> Option<(Armed, OfficePaneDeadline)> {
    let id = next_id.checked_add(1)?;
    *next_id = id;
    let (cancel, deadline) = OfficePaneDeadline::start(id, delay_ms);
    Some((
        Armed {
            id,
            _cancel: cancel,
        },
        deadline,
    ))
}

#[cfg(test)]
mod tests {
    use super::{OfficeCapacityObservation, OfficeCapacityRetry};

    fn stalled() -> OfficeCapacityObservation {
        OfficeCapacityObservation {
            stopped: false,
            working: false,
            screen: Some(
                "■ Selected model is at capacity.\n›\n  mock-model high · /owned/fixture".into(),
            ),
            glyph: "›".into(),
        }
    }

    #[test]
    fn check_and_retry_callbacks_must_present_their_own_deadlines_once() {
        let mut owner = OfficeCapacityRetry::new(Some(vec![1000, 2000]));
        let check = owner
            .note_output("Selected model is at capacity.".into())
            .unwrap()
            .id();
        let retry = owner
            .check(stalled(), Some(check))
            .unwrap()
            .deadline
            .unwrap()
            .id();
        assert!(owner.check(stalled(), Some(check)).is_none());
        assert!(owner.fire(stalled(), check).is_none());
        let attempt = owner.fire(stalled(), retry).unwrap();
        assert_eq!(attempt.id, retry);
        assert!(owner.fire(stalled(), retry).is_none());
        assert!(owner.finish_attempt(retry, true).unwrap().retried);
        assert!(owner.finish_attempt(retry, true).is_none());
    }

    #[test]
    fn even_a_released_move_hold_revokes_the_original_key_admission() {
        let mut owner = OfficeCapacityRetry::new(Some(vec![1000, 2000]));
        let retry = owner.check(stalled(), None).unwrap().deadline.unwrap().id();
        assert!(owner.fire(stalled(), retry).is_some());
        assert!(owner.attempt_current(retry));
        let hold = owner.pause();
        assert!(owner.release(hold));
        assert!(!owner.attempt_current(retry));
        let settlement = owner.finish_attempt(retry, false).unwrap();
        assert!(!settlement.retried);
        assert!(settlement.recheck);
        let deadline = owner.check(stalled(), None).unwrap().deadline.unwrap();
        assert_eq!(deadline.delay_ms(), 2000.0);
        owner.destroy();
        assert!(owner.fire(stalled(), deadline.id()).is_none());
        assert!(
            owner
                .note_output("Selected model is at capacity.".into())
                .is_none()
        );
    }
}
