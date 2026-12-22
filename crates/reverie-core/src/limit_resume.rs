//! Schedule and fence session resumes based on a provider's usage-limit reset.

const BUFFER_MS: f64 = 120_000.0;
const MIN_DELAY_MS: f64 = 5_000.0;
const RETRY_MS: f64 = 300_000.0;
const DEDUP_MS: f64 = 90_000.0;

pub const FOLLOWUP_DELAY_MS: u32 = 600;

#[derive(Clone, Copy)]
pub struct Schedule {
    pub at: f64,
    pub generation: u32,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Armed(Schedule),
    Resuming(u32),
}

#[derive(Default)]
pub struct LimitResume {
    pub enabled: bool,
    phase: Phase,
    generation: u32,
    attempts: u32,
}

impl LimitResume {
    pub fn scheduled_at(&self) -> Option<f64> {
        match self.phase {
            Phase::Armed(schedule) => Some(schedule.at),
            _ => None,
        }
    }

    pub fn accepts_detection(&self) -> bool {
        self.enabled && !matches!(self.phase, Phase::Resuming(_))
    }

    pub fn observe(&mut self, reset_at: f64, now: f64) -> Option<Schedule> {
        if !self.accepts_detection() {
            return None;
        }
        let overdue = reset_at <= now;
        let at = if overdue {
            now + RETRY_MS
        } else {
            (reset_at + BUFFER_MS).max(now + MIN_DELAY_MS)
        };
        if self
            .scheduled_at()
            .is_some_and(|current| overdue || at >= current - DEDUP_MS)
        {
            return None;
        }
        Some(self.arm(at))
    }

    pub fn restore(&mut self, enabled: bool, resume_at: Option<f64>, now: f64) -> Option<Schedule> {
        self.enabled = enabled;
        let resume_at = resume_at.filter(|value| *value != 0.0 && !value.is_nan())?;
        enabled.then(|| self.arm(resume_at.max(now + MIN_DELAY_MS)))
    }

    fn arm(&mut self, at: f64) -> Schedule {
        self.generation = self.generation.wrapping_add(1);
        let schedule = Schedule {
            at,
            generation: self.generation,
        };
        self.phase = Phase::Armed(schedule);
        schedule
    }

    pub fn begin(&mut self, generation: u32) -> bool {
        if !self.enabled
            || !matches!(self.phase, Phase::Armed(schedule) if schedule.generation == generation)
        {
            return false;
        }
        self.attempts = self.attempts.saturating_add(1);
        self.phase = Phase::Resuming(generation);
        true
    }

    pub fn is_resuming(&self, generation: u32) -> bool {
        self.enabled && matches!(self.phase, Phase::Resuming(active) if active == generation)
    }

    pub fn finish(&mut self, generation: u32) -> Option<u32> {
        if !self.is_resuming(generation) {
            return None;
        }
        self.phase = Phase::Idle;
        Some(self.attempts)
    }

    pub fn cancel(&mut self, working: bool) -> bool {
        if working {
            self.attempts = 0;
        }
        !matches!(std::mem::take(&mut self.phase), Phase::Idle)
    }
}
