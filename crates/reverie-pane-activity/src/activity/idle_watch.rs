use super::{
    IDLE_RECHECK_MS, IDLE_SILENCE_MS, IdleConfirmation, PANE_PROBE_RECHECK_MS, confirm_idle,
    is_pane_quiet,
};

const INITIAL_IDLE_DELAY_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IdleWait {
    pub id: u32,
    pub delay_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdleCheckStep {
    Read,
    Retry(IdleWait),
    Working(IdleWait),
    AnnounceIdle,
    AlreadyIdle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pending {
    Timer(u32),
    Capture(u32),
}

/// A composer repaint starts one quiet-pane check for the current terminal client.
#[derive(Default)]
pub struct IdleCheck {
    sequence: u32,
    pending: Option<Pending>,
}

impl IdleCheck {
    pub fn composer_seen(&mut self) -> Option<IdleWait> {
        if self.pending.is_some() {
            return None;
        }
        self.schedule(INITIAL_IDLE_DELAY_MS)
    }

    pub fn elapsed(&mut self, id: u32, last_activity_at: u64, now: u64) -> Option<IdleCheckStep> {
        if self.pending != Some(Pending::Timer(id)) {
            return None;
        }
        if is_pane_quiet(last_activity_at, now, IDLE_SILENCE_MS) {
            self.pending = Some(Pending::Capture(id));
            return Some(IdleCheckStep::Read);
        }
        self.schedule(IDLE_RECHECK_MS).map(IdleCheckStep::Retry)
    }

    pub fn observed(
        &mut self,
        id: u32,
        working: Option<Option<bool>>,
        last_activity_at: u64,
        now: u64,
        needs_idle_event: bool,
    ) -> Option<IdleCheckStep> {
        if self.pending != Some(Pending::Capture(id)) {
            return None;
        }
        self.pending = None;
        match confirm_idle(working, last_activity_at, now, needs_idle_event) {
            IdleConfirmation::Recheck => self.schedule(IDLE_RECHECK_MS).map(IdleCheckStep::Retry),
            IdleConfirmation::Working => self
                .schedule(PANE_PROBE_RECHECK_MS)
                .map(IdleCheckStep::Working),
            IdleConfirmation::AnnounceIdle => Some(IdleCheckStep::AnnounceIdle),
            IdleConfirmation::AlreadyIdle => Some(IdleCheckStep::AlreadyIdle),
        }
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn cancel_id(&mut self, id: u32) {
        if self.pending.is_some_and(|pending| match pending {
            Pending::Timer(current) | Pending::Capture(current) => current == id,
        }) {
            self.pending = None;
        }
    }

    fn schedule(&mut self, delay_ms: u64) -> Option<IdleWait> {
        self.pending = None;
        let id = self.sequence.checked_add(1)?;
        self.sequence = id;
        self.pending = Some(Pending::Timer(id));
        Some(IdleWait { id, delay_ms })
    }
}
