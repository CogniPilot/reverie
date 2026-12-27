//! One observed runtime and one dispatch for an employee wake.
use crate::session_terminal::PaneEndResult;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Local,
    Native,
    Docker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    LocalRunning,
    LocalStopped,
    Healthy,
    Dead,
    Unknown,
    Docker,
}

impl Observation {
    fn backend(self) -> Backend {
        match self {
            Self::LocalRunning | Self::LocalStopped => Backend::Local,
            Self::Healthy | Self::Dead | Self::Unknown => Backend::Native,
            Self::Docker => Backend::Docker,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Claim,
    RecordRunning,
    HealthUnknown,
    Changed,
    Limited,
    Restore,
    Attach,
    Inspect,
    Announce,
    Prompt,
    Failed,
    Unconfirmed,
    Stopped,
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Restored,
    Refused,
    Attached,
    Stopped,
    Unconfirmed,
}

enum Phase {
    New,
    Prepared(Backend),
    Preserved,
    Issued(Backend),
    Inspecting,
    Finished,
}

/// Selection and post-claim observation must agree on the original backend.
/// No second command may be issued, even when the answer is lost.
pub struct Dispatch {
    phase: Phase,
    automatic: bool,
}

impl Dispatch {
    pub fn new(automatic: bool) -> Self {
        Self {
            phase: Phase::New,
            automatic,
        }
    }

    pub fn prepare(&mut self, observed: Observation) -> Step {
        if !matches!(self.phase, Phase::New) {
            return self.interrupt();
        }
        self.select(observed, false)
    }

    /// No observation means the attempt budget refused the claim.
    pub fn claimed(&mut self, current: bool, observed: Option<Observation>) -> Step {
        let Phase::Prepared(original) = self.phase else {
            return self.interrupt();
        };
        self.phase = Phase::Finished;
        if !current {
            return Step::Changed;
        }
        let Some(observed) = observed else {
            return Step::Limited;
        };
        if observed.backend() != original {
            return Step::Changed;
        }
        self.select(observed, true)
    }

    fn select(&mut self, observed: Observation, claimed: bool) -> Step {
        self.phase = Phase::Finished;
        let backend = observed.backend();
        match observed {
            Observation::Healthy | Observation::LocalRunning => {
                self.phase = Phase::Preserved;
                Step::RecordRunning
            }
            Observation::Unknown => Step::HealthUnknown,
            _ if !claimed => {
                self.phase = Phase::Prepared(backend);
                Step::Claim
            }
            Observation::Docker | Observation::Dead | Observation::LocalStopped => {
                self.phase = Phase::Issued(backend);
                if backend == Backend::Docker {
                    Step::Attach
                } else {
                    Step::Restore
                }
            }
        }
    }

    pub fn started(&mut self, current: bool, reply: Reply) -> Step {
        // An unsolicited completion cannot prove that no command was sent.
        let Phase::Issued(backend) = std::mem::replace(&mut self.phase, Phase::Finished) else {
            return Step::Unconfirmed;
        };
        if !current {
            return Step::Unconfirmed;
        }
        match (backend, reply) {
            (Backend::Docker, Reply::Attached) => {
                self.phase = Phase::Inspecting;
                Step::Inspect
            }
            (Backend::Docker, Reply::Stopped) => Step::Stopped,
            (Backend::Docker, Reply::Unconfirmed) => Step::Failed,
            (Backend::Local | Backend::Native, Reply::Restored) => self.announce(),
            (Backend::Local | Backend::Native, Reply::Refused) => Step::Failed,
            _ => Step::Unconfirmed,
        }
    }

    pub fn inspected(&mut self, current: bool, result: PaneEndResult) -> Step {
        let Phase::Inspecting = std::mem::replace(&mut self.phase, Phase::Finished) else {
            return Step::Unconfirmed;
        };
        match result {
            PaneEndResult::Changed => Step::Unconfirmed,
            _ if !current => Step::Unconfirmed,
            PaneEndResult::Ended => Step::Ended,
            PaneEndResult::NoExit => self.announce(),
        }
    }

    fn announce(&self) -> Step {
        if self.automatic {
            Step::Prompt
        } else {
            Step::Announce
        }
    }

    pub fn interrupt(&mut self) -> Step {
        let phase = std::mem::replace(&mut self.phase, Phase::Finished);
        match phase {
            Phase::New | Phase::Prepared(_) | Phase::Preserved => Step::Failed,
            Phase::Issued(_) | Phase::Inspecting | Phase::Finished => Step::Unconfirmed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Dispatch, Observation, PaneEndResult, Reply, Step};

    fn selected(automatic: bool, observed: Observation) -> Dispatch {
        let mut dispatch = Dispatch::new(automatic);
        assert_eq!(dispatch.prepare(observed), Step::Claim);
        dispatch
    }

    fn issued(automatic: bool, observed: Observation) -> Dispatch {
        let mut dispatch = selected(automatic, observed);
        let expected = if observed == Observation::Docker {
            Step::Attach
        } else {
            Step::Restore
        };
        assert_eq!(dispatch.claimed(true, Some(observed)), expected);
        dispatch
    }

    #[test]
    fn only_the_prepared_backend_may_be_dispatched() {
        let observations = [
            Observation::Docker,
            Observation::Dead,
            Observation::LocalStopped,
        ];
        for original in observations {
            for changed in observations.into_iter().filter(|next| *next != original) {
                let mut dispatch = selected(false, original);
                assert_eq!(dispatch.claimed(true, Some(changed)), Step::Changed);
                assert_eq!(dispatch.claimed(true, Some(original)), Step::Unconfirmed);
            }
            let mut revoked = selected(false, original);
            assert_eq!(revoked.claimed(false, Some(original)), Step::Changed);
            let mut refused = selected(false, original);
            assert_eq!(refused.claimed(true, None), Step::Limited);
            let mut duplicate = issued(false, original);
            assert_eq!(duplicate.claimed(true, Some(original)), Step::Unconfirmed);
        }
    }

    #[test]
    fn health_is_decisive_before_and_after_the_claim() {
        for (original, observed, expected) in [
            (Observation::Dead, Observation::Unknown, Step::HealthUnknown),
            (Observation::Dead, Observation::Healthy, Step::RecordRunning),
            (
                Observation::LocalStopped,
                Observation::LocalRunning,
                Step::RecordRunning,
            ),
        ] {
            assert_eq!(Dispatch::new(true).prepare(observed), expected);
            let mut dispatch = selected(false, original);
            assert_eq!(dispatch.claimed(true, Some(observed)), expected);
            assert_eq!(dispatch.started(true, Reply::Restored), Step::Unconfirmed);
        }
    }

    #[test]
    fn only_an_issued_restore_can_publish_and_only_an_automatic_pass_prompts() {
        assert_eq!(selected(true, Observation::Dead).interrupt(), Step::Failed);
        let mut preserved = selected(true, Observation::Dead);
        assert_eq!(
            preserved.claimed(true, Some(Observation::Healthy)),
            Step::RecordRunning
        );
        assert_eq!(preserved.interrupt(), Step::Failed);
        let mut unsolicited = Dispatch::new(true);
        assert_eq!(
            unsolicited.started(true, Reply::Restored),
            Step::Unconfirmed
        );
        assert_eq!(unsolicited.prepare(Observation::Dead), Step::Unconfirmed);
        for observed in [Observation::Dead, Observation::LocalStopped] {
            assert_eq!(issued(true, observed).interrupt(), Step::Unconfirmed);
            for (automatic, current, reply, expected) in [
                (true, true, Reply::Restored, Step::Prompt),
                (false, true, Reply::Restored, Step::Announce),
                (true, true, Reply::Refused, Step::Failed),
                (true, false, Reply::Refused, Step::Unconfirmed),
                (true, false, Reply::Restored, Step::Unconfirmed),
                (true, true, Reply::Attached, Step::Unconfirmed),
            ] {
                let mut dispatch = issued(automatic, observed);
                assert_eq!(dispatch.started(current, reply), expected);
                assert_eq!(dispatch.started(true, Reply::Restored), Step::Unconfirmed);
            }
        }
    }

    #[test]
    fn a_docker_reply_never_bypasses_the_original_terminal_observation() {
        for (reply, expected) in [
            (Reply::Restored, Step::Unconfirmed),
            (Reply::Unconfirmed, Step::Failed),
            (Reply::Stopped, Step::Stopped),
        ] {
            assert_eq!(
                issued(true, Observation::Docker).started(true, reply),
                expected
            );
        }
        for (automatic, current, read, expected) in [
            (true, true, PaneEndResult::NoExit, Step::Prompt),
            (false, true, PaneEndResult::NoExit, Step::Announce),
            (true, true, PaneEndResult::Ended, Step::Ended),
            (true, true, PaneEndResult::Changed, Step::Unconfirmed),
            (true, false, PaneEndResult::NoExit, Step::Unconfirmed),
        ] {
            let mut dispatch = issued(automatic, Observation::Docker);
            assert_eq!(dispatch.started(true, Reply::Attached), Step::Inspect);
            assert_eq!(dispatch.inspected(current, read), expected);
            assert_eq!(
                dispatch.inspected(true, PaneEndResult::NoExit),
                Step::Unconfirmed
            );
        }
    }
}
