//! Working observations, original shared probes and idle confirmation belong to one session.
use crate::deadline::{Deadline, ObservationTimer, ScheduledPane};
pub use reverie_contracts::terminal_lane_v1::session_pane::IdleAction;
use reverie_pane_activity::activity::{IdleCheck, IdleCheckStep, IdleWait, PaneActivity};

pub struct IdleStep {
    pub action: IdleAction,
    pub next: Option<ScheduledPane>,
}

#[derive(Default)]
pub struct PaneOwner {
    activity: PaneActivity,
    check: IdleCheck,
    timer: Option<ObservationTimer>,
    shared: Option<u32>,
}

impl PaneOwner {
    pub fn working(&self) -> bool {
        self.activity.working()
    }
    pub fn note_working(&mut self) -> bool {
        self.activity.note_working()
    }
    pub fn note_idle(&mut self) {
        self.activity.note_idle();
    }
    pub fn watching(&self) -> Option<&str> {
        self.activity.watching()
    }
    pub fn clear_watching(&mut self) {
        self.activity.clear_watching();
    }
    pub fn probe_working(&self) -> Option<bool> {
        self.activity.probe_working()
    }
    pub fn begin_probe(&mut self, now: u64) -> Option<u32> {
        self.activity.begin_probe(now)
    }
    pub fn probe_in_flight(&self) -> bool {
        self.shared.is_some()
    }
    pub fn share_probe(&mut self, id: u32) -> bool {
        if !self.activity.probe_current(id) || self.shared.is_some() {
            return false;
        }
        self.shared = Some(id);
        true
    }
    pub fn join_probe(&self) -> Option<u32> {
        self.shared
    }
    pub fn unshare_probe(&mut self, id: u32) -> bool {
        self.shared.take_if(|current| *current == id).is_some()
    }
    pub fn complete_probe(
        &mut self,
        id: u32,
        working: Option<bool>,
        watching: Option<String>,
    ) -> Option<bool> {
        self.activity.complete_probe(id, working, watching)
    }
    pub fn settle_probe(&mut self, id: u32) -> bool {
        self.activity.cancel_probe(id);
        self.unshare_probe(id)
    }
    pub fn composer_seen(&mut self) -> Option<ScheduledPane> {
        let wait = self.check.composer_seen()?;
        Some(self.schedule(wait))
    }
    pub fn elapsed(&mut self, id: u32, last_activity_at: u64, now: u64) -> Option<IdleStep> {
        let step = self.check.elapsed(id, last_activity_at, now)?;
        self.timer = None;
        Some(self.reply(step))
    }
    pub fn observed(
        &mut self,
        id: u32,
        current: bool,
        working: Option<bool>,
        last_activity_at: u64,
        now: u64,
        starting: bool,
    ) -> Option<IdleStep> {
        let step = self.check.observed(
            id,
            current.then_some(working),
            last_activity_at,
            now,
            starting || self.activity.working(),
        )?;
        Some(self.reply(step))
    }
    pub fn discard_reads(&mut self) -> Option<u32> {
        self.check.cancel();
        self.activity.discard_probes();
        self.timer = None;
        self.shared.take()
    }
    pub fn deadline(&self, id: u32) -> Option<Deadline> {
        self.timer
            .as_ref()
            .filter(|timer| timer.id() == id)
            .map(ObservationTimer::deadline)
    }
    pub fn release_idle(&mut self, id: u32) {
        self.check.cancel_id(id);
        if self.timer.as_ref().is_some_and(|timer| timer.id() == id) {
            self.timer = None;
        }
    }
    fn schedule(&mut self, wait: IdleWait) -> ScheduledPane {
        let timer = ObservationTimer::start(wait.id, wait.delay_ms);
        let scheduled = timer.scheduled();
        self.timer = Some(timer);
        scheduled
    }
    fn reply(&mut self, step: IdleCheckStep) -> IdleStep {
        let (action, wait) = match step {
            IdleCheckStep::Read => (IdleAction::Read, None),
            IdleCheckStep::Retry(wait) => (IdleAction::Recheck, Some(wait)),
            IdleCheckStep::Working(wait) => (IdleAction::Working, Some(wait)),
            IdleCheckStep::AnnounceIdle => (IdleAction::AnnounceIdle, None),
            IdleCheckStep::AlreadyIdle => (IdleAction::AlreadyIdle, None),
        };
        IdleStep {
            action,
            next: wait.map(|wait| self.schedule(wait)),
        }
    }
}

#[cfg(test)]
mod tests;
