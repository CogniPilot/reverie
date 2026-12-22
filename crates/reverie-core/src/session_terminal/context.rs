//! Volatile conversation and compaction observations for one Office session.

use super::SessionTerminal;
use crate::terminal_composer::verification::SETTLE_MS;

const COMPACTION_MAX_MS: f64 = 15. * 60_000.;

#[derive(Clone, Copy)]
pub enum CompactionReport {
    Started,
    Finished,
    Interrupted,
}

impl CompactionReport {
    pub fn parse(report: &str) -> Option<Self> {
        match report {
            "started" => Some(Self::Started),
            "finished" => Some(Self::Finished),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Finished => "finished",
            Self::Interrupted => "interrupted",
        }
    }
}

pub(super) struct Compaction {
    since: f64,
    deadline: f64,
}

#[derive(Default)]
pub(super) struct Submission {
    at: f64,
    monotonic: Option<f64>,
}

impl SessionTerminal {
    pub fn compacting_since(&self) -> Option<f64> {
        self.compaction.as_ref().map(|compaction| compaction.since)
    }

    pub fn note_compaction(&mut self, report: CompactionReport, now: f64, monotonic: f64) -> bool {
        match report {
            CompactionReport::Started => self.begin_compaction(now, monotonic),
            CompactionReport::Finished => {
                self.context.record(ResetCause::Compaction, now);
                self.compaction.take().is_some()
            }
            CompactionReport::Interrupted => self.compaction.take().is_some(),
        }
    }

    fn begin_compaction(&mut self, now: f64, monotonic: f64) -> bool {
        if self.compaction.is_some() || !valid_time(now) || !valid_time(monotonic) {
            return false;
        }
        self.compaction = Some(Compaction {
            since: now,
            deadline: monotonic + COMPACTION_MAX_MS,
        });
        true
    }

    pub fn compaction_remaining(&self, monotonic: f64) -> Option<f64> {
        self.compaction
            .as_ref()
            .filter(|_| valid_time(monotonic))
            .map(|compaction| (compaction.deadline - monotonic).max(0.))
    }

    pub fn expire_compaction(&mut self, monotonic: f64) -> bool {
        self.compaction_remaining(monotonic) == Some(0.) && self.compaction.take().is_some()
    }

    pub fn last_submit_at(&self) -> f64 {
        self.submission.at
    }

    pub fn restore_submission(&mut self, at: f64) {
        if valid_time(at) {
            self.submission = Submission {
                at,
                monotonic: None,
            };
        }
    }

    pub fn record_submission(&mut self, at: f64, monotonic: f64) {
        if valid_time(at) && valid_time(monotonic) {
            self.submission = Submission {
                at,
                monotonic: Some(monotonic),
            };
        }
    }

    pub fn submission_settling(&self, monotonic: f64) -> bool {
        self.submission
            .monotonic
            .is_some_and(|at| (0. ..f64::from(SETTLE_MS)).contains(&(monotonic - at)))
    }
}

fn valid_time(at: f64) -> bool {
    at.is_finite() && at >= 0.
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ResetCause {
    Compaction,
    NewConversation,
    SessionStart,
}

impl ResetCause {
    pub fn parse(cause: &str) -> Option<Self> {
        match cause {
            "compaction" => Some(Self::Compaction),
            "new-conversation" => Some(Self::NewConversation),
            "session-start" => Some(Self::SessionStart),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Compaction => "compaction",
            Self::NewConversation => "new-conversation",
            Self::SessionStart => "session-start",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct ContextReset {
    pub count: u64,
    pub at: f64,
    pub cause: Option<ResetCause>,
    pub conversation_at: f64,
}

impl ContextReset {
    pub(super) fn record(&mut self, cause: ResetCause, at: f64) {
        if !valid_time(at) {
            return;
        }
        self.count = self.count.saturating_add(1);
        self.at = at;
        self.cause = Some(cause);
        if cause != ResetCause::Compaction {
            self.conversation_at = at;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::PanePlacement;

    #[test]
    fn compaction_preserves_the_last_conversation_start() {
        let mut context = ContextReset::default();
        context.record(ResetCause::Compaction, 1.);
        assert_eq!(context.conversation_at, 0.);
        context.record(ResetCause::SessionStart, 2.);
        context.record(ResetCause::Compaction, 3.);
        assert_eq!(context.conversation_at, 2.);
        assert_eq!(context.at, 3.);
        assert_eq!(context.count, 3);
        context.record(ResetCause::NewConversation, 4.);
        context.record(ResetCause::SessionStart, f64::NAN);
        assert_eq!(context.conversation_at, 4.);
        assert_eq!(context.count, 4);
        assert!(context.cause == Some(ResetCause::NewConversation));
    }

    #[test]
    fn repeated_compaction_start_does_not_extend_the_deadline() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        assert!(terminal.note_compaction(CompactionReport::Started, 1200., 10.));
        assert!(!terminal.note_compaction(CompactionReport::Started, 1300., 20.));
        assert_eq!(terminal.compacting_since(), Some(1200.));
        assert_eq!(
            terminal.compaction_remaining(20.),
            Some(COMPACTION_MAX_MS - 10.)
        );
        assert!(!terminal.expire_compaction(COMPACTION_MAX_MS + 9.));
        assert!(terminal.expire_compaction(COMPACTION_MAX_MS + 10.));
        assert!(terminal.compacting_since().is_none());
        assert_eq!(terminal.context_reset().count, 0);
        assert!(!terminal.note_compaction(CompactionReport::Finished, 1400., 30.));
        assert_eq!(terminal.context_reset().count, 1);
    }

    #[test]
    fn saved_submission_time_does_not_quietly_arm_a_new_settling_window() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        terminal.restore_submission(1600.);
        assert_eq!(terminal.last_submit_at(), 1600.);
        assert!(!terminal.submission_settling(0.));
        terminal.record_submission(1650., 50.);
        assert_eq!(terminal.last_submit_at(), 1650.);
        assert!(terminal.submission_settling(f64::from(SETTLE_MS) + 49.));
        assert!(!terminal.submission_settling(f64::from(SETTLE_MS) + 50.));
    }
}
