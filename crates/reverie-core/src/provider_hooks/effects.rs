use super::{Admission, Approval, Authority, Capability, Configuration};
use crate::{session_terminal::context::CompactionReport, session_waits::Signal};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub enum Prompt {
    Permission,
    Question,
    Idle,
}

impl Prompt {
    pub fn label(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
            Self::Idle => "idle",
        }
    }
}

/// Session observations used for both wait eligibility and report admission.
#[derive(Clone, Copy)]
pub struct Supervisor {
    pub reporting: bool,
    pub reachable: bool,
}

impl Capability {
    /// A catalog query has no workspace evidence. A running session must
    /// present the configuration of its own launch.
    pub fn available(self, workspace: Option<Configuration>, supervisor: Supervisor) -> bool {
        match self {
            Self::None => false,
            Self::Always => workspace.is_none_or(|state| state == Configuration::Prepared),
            Self::Supervised => supervisor.reporting && supervisor.reachable,
        }
    }
}

pub struct Report<'a> {
    pub live: bool,
    pub capability: Capability,
    pub supervisor: Supervisor,
    pub presented: Option<&'a str>,
    pub event: &'a str,
    pub source: Option<&'a str>,
    pub sequence: Option<f64>,
}

/// The retry window belongs to one live authority. Reusing a saved session ID
/// cannot inherit another object's watermark, and other sessions cannot evict it.
#[derive(Default)]
pub(super) struct SupervisedSequence(Option<(f64, Instant)>);

impl SupervisedSequence {
    fn observe(&mut self, sequence: f64, now: Instant) -> bool {
        if !sequence.is_finite()
            || self.0.is_some_and(|(previous, at)| {
                sequence <= previous && now.saturating_duration_since(at) < Duration::from_secs(60)
            })
        {
            return false;
        }
        self.0 = Some((sequence, now));
        true
    }
}

impl Authority {
    /// Decide all effects and capture the matching provider in one operation.
    /// Refused or preparing callbacks never consume an ordered report.
    pub fn accept_report(&mut self, report: Report<'_>, now: Instant) -> Option<Effects> {
        let admission = self.admit(report.live, report.capability, report.presented);
        let workspace = match admission {
            Admission::Refused | Admission::Preparing => return None,
            Admission::LegacyAttachment => None,
            Admission::Current | Admission::Supervised => Some(self.configuration()),
        };
        if !report.capability.available(workspace, report.supervisor) {
            return None;
        }
        let approval = self.capture_approval(report.live, report.capability)?;
        if report.source == Some("dsh-status-shim")
            && (admission != Admission::Supervised
                || report
                    .sequence
                    .is_some_and(|seq| !self.supervised.observe(seq, now)))
        {
            return None;
        }
        Some(admission.effects(report.event, approval))
    }
}

pub struct Effects {
    pub approval: Approval,
    pub answer_in_terminal: bool,
    pub signal: Option<Signal>,
    pub prompt: Option<Prompt>,
    pub clears_prompt: bool,
    pub compaction: Option<CompactionReport>,
}

impl Admission {
    fn effects(self, event: &str, approval: Approval) -> Effects {
        Effects {
            approval,
            answer_in_terminal: self == Self::Supervised,
            signal: self.signal(event, true),
            prompt: match event {
                "permission_prompt" => Some(Prompt::Permission),
                "elicitation_dialog" => Some(Prompt::Question),
                "idle_prompt" => Some(Prompt::Idle),
                _ => None,
            },
            clears_prompt: matches!(
                event,
                "stop" | "elicitation_complete" | "elicitation_response" | "agent_working"
            ),
            compaction: match event {
                "compact_started" => Some(CompactionReport::Started),
                "compact_finished" => Some(CompactionReport::Finished),
                "stop" | "prompt_submitted" => Some(CompactionReport::Interrupted),
                _ => None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_hooks::Generation;

    fn supervised(sequence: f64) -> Report<'static> {
        Report {
            live: true,
            capability: Capability::Supervised,
            supervisor: Supervisor {
                reporting: true,
                reachable: true,
            },
            presented: None,
            event: "stop",
            source: Some("dsh-status-shim"),
            sequence: Some(sequence),
        }
    }

    #[test]
    fn retries_are_scoped_to_the_session_and_do_not_prolong_the_quiet_window() {
        let mut first = Authority::default();
        let mut other = Authority::default();
        let start = Instant::now();
        let accepted = first.accept_report(supervised(7.0), start).unwrap();
        assert!(accepted.answer_in_terminal);
        assert_eq!(accepted.signal, Some(Signal::Stop));
        for value in [7.0, 1.0, f64::NAN, f64::INFINITY] {
            assert!(
                first
                    .accept_report(supervised(value), start + Duration::from_secs(59))
                    .is_none()
            );
        }
        assert!(other.accept_report(supervised(1.0), start).is_some());
        assert!(
            first
                .accept_report(supervised(1.0), start + Duration::from_secs(60))
                .is_some()
        );
        assert!(
            !accepted
                .approval
                .current(&other, true, Capability::Supervised)
        );
        first.fence();
        assert!(
            !accepted
                .approval
                .current(&first, true, Capability::Supervised)
        );
    }

    #[test]
    fn refused_reports_cannot_publish_or_advance_the_order() {
        let mut session = Authority::default();
        let now = Instant::now();
        let mut disabled = supervised(8.0);
        disabled.supervisor.reporting = false;
        let mut remote = supervised(8.0);
        remote.supervisor.reachable = false;
        let stopped = Report {
            live: false,
            ..supervised(8.0)
        };
        for report in [disabled, remote, stopped] {
            assert!(session.accept_report(report, now).is_none());
        }
        assert!(session.accept_report(supervised(1.0), now).is_some());
    }

    #[test]
    fn configured_report_effects_require_the_original_generation_and_reporter() {
        let mut session = Authority::default();
        session.attach_verified_worker(Generation::parse("first".into()));
        let now = Instant::now();
        let configured = |presented| Report {
            capability: Capability::Always,
            presented,
            source: None,
            sequence: None,
            event: "permission_prompt",
            ..supervised(0.0)
        };
        for presented in [None, Some("different")] {
            assert!(session.accept_report(configured(presented), now).is_none());
        }
        let shim = Report {
            source: Some("dsh-status-shim"),
            ..configured(Some("first"))
        };
        assert!(session.accept_report(shim, now).is_none());
        let prompt = session
            .accept_report(configured(Some("first")), now)
            .unwrap();
        assert!(!prompt.answer_in_terminal);
        assert!(matches!(prompt.prompt, Some(Prompt::Permission)));
        assert_eq!(prompt.signal, Some(Signal::Blocked));
        session.restore_attachment();
        assert!(!prompt.approval.current(&session, true, Capability::Always));
        let legacy = session.accept_report(configured(None), now).unwrap();
        assert_eq!(legacy.signal, None);
        assert!(matches!(legacy.prompt, Some(Prompt::Permission)));
    }
}
