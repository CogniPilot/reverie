//! Schedule and fence session resumes based on a provider's usage-limit reset.
use crate::{provider_usage::Reset, terminal_composer::strip_ansi_units};
use std::borrow::Cow;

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

pub enum Capture<'a> {
    Output(&'a [u16]),
    Scrollback(&'a [u16]),
}

pub struct Observation {
    pub schedule: Schedule,
    pub reset_at: f64,
    pub matched: Vec<u16>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Armed(Schedule),
    Dismissing(u32),
    FollowingUp(u32),
}

pub enum ResumeStart {
    Dismiss,
    AlreadyWorking,
}

#[derive(Default)]
pub struct LimitResume {
    enabled: bool,
    phase: Phase,
    generation: u32,
    attempts: u32,
    pending_report: Option<u32>,
}

impl LimitResume {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn configure(&mut self, enabled: bool) -> bool {
        self.enabled = enabled;
        !enabled && self.cancel(false)
    }

    pub fn scheduled_at(&self) -> Option<f64> {
        match self.phase {
            Phase::Armed(schedule) => Some(schedule.at),
            _ => None,
        }
    }

    fn accepts_detection(&self) -> bool {
        self.enabled && matches!(self.phase, Phase::Idle | Phase::Armed(_))
    }

    /// Capture once using the same observation clock for detection and scheduling.
    /// Buffered notices must still be current when the setting is enabled.
    pub fn observe_capture(
        &mut self,
        capture: Capture<'_>,
        now: f64,
        detect: impl FnOnce(&[u16], f64) -> Option<Reset<'_>>,
    ) -> Option<Observation> {
        if !self.accepts_detection() {
            return None;
        }
        let clean = match capture {
            Capture::Output(clean) => Cow::Borrowed(clean),
            Capture::Scrollback(raw) => strip_ansi_units(raw),
        };
        let reset = detect(&clean, now)?;
        let reset_at = reset.at as f64;
        if matches!(capture, Capture::Scrollback(_)) && reset_at <= now {
            return None;
        }
        Some(Observation {
            schedule: self.observe(reset_at, now)?,
            reset_at,
            matched: reset.matched.to_vec(),
        })
    }

    fn observe(&mut self, reset_at: f64, now: f64) -> Option<Schedule> {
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
        self.arm(at)
    }

    pub fn restore(&mut self, enabled: bool, resume_at: Option<f64>, now: f64) -> Option<Schedule> {
        self.configure(enabled);
        if !enabled {
            return None;
        }
        let resume_at = resume_at.filter(|value| *value != 0.0 && value.is_finite())?;
        self.arm(resume_at.max(now + MIN_DELAY_MS))
    }

    fn arm(&mut self, at: f64) -> Option<Schedule> {
        self.generation = self.generation.checked_add(1)?;
        self.pending_report = None;
        let schedule = Schedule {
            at,
            generation: self.generation,
        };
        self.phase = Phase::Armed(schedule);
        Some(schedule)
    }

    pub fn begin(&mut self, generation: u32, working: bool) -> Option<ResumeStart> {
        if !self.enabled
            || !matches!(self.phase, Phase::Armed(schedule) if schedule.generation == generation)
        {
            return None;
        }
        if working {
            self.cancel(true);
            return Some(ResumeStart::AlreadyWorking);
        }
        self.attempts = self.attempts.saturating_add(1);
        self.phase = Phase::Dismissing(generation);
        Some(ResumeStart::Dismiss)
    }

    pub fn dismissed(&mut self, generation: u32) -> bool {
        if !self.enabled || !matches!(self.phase, Phase::Dismissing(active) if active == generation)
        {
            return false;
        }
        self.phase = Phase::FollowingUp(generation);
        true
    }

    pub fn abandon_dismissal(&mut self, generation: u32) -> bool {
        if !matches!(self.phase, Phase::Dismissing(active) if active == generation) {
            return false;
        }
        self.phase = Phase::Idle;
        true
    }

    pub fn finish(&mut self, generation: u32) -> bool {
        if !self.enabled
            || !matches!(self.phase, Phase::FollowingUp(active) if active == generation)
        {
            return false;
        }
        self.phase = Phase::Idle;
        self.pending_report = Some(generation);
        true
    }

    pub fn dismissal_current(&self, generation: u32) -> bool {
        self.enabled && matches!(self.phase, Phase::Dismissing(active) if active == generation)
    }

    pub fn continue_current(&self, generation: u32) -> bool {
        self.enabled && self.pending_report == Some(generation)
    }

    pub fn retire(&mut self, generation: u32) {
        if self.generation == generation {
            self.cancel(false);
        }
    }

    /// A command may settle after new work, a replacement schedule, or a stop.
    pub fn settle(&mut self, generation: u32) -> Option<u32> {
        if self.pending_report != Some(generation) {
            return None;
        }
        self.pending_report = None;
        Some(self.attempts)
    }

    pub fn cancel(&mut self, working: bool) -> bool {
        if working {
            self.attempts = 0;
        }
        let awaiting_report = self.pending_report.take().is_some();
        !matches!(std::mem::take(&mut self.phase), Phase::Idle) || awaiting_report
    }
}

#[cfg(test)]
mod tests;
