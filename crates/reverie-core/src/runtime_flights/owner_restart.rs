//! Order the effects of a restart of the original registered session.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerRestartEffect {
    ClaimIntent,
    Launch,
    Rollback,
    PreserveUnconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerRestartFeedback {
    Completed,
    Refused,
    Failed,
    DispatchUnconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerRestartOutcome {
    Started,
    Refused,
    Failed(OwnerRestartEffect),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerRestartStep {
    ClaimIntent,
    Launch,
    Rollback(Option<OwnerRestartEffect>),
    PreserveUnconfirmed(OwnerRestartEffect),
}

impl OwnerRestartStep {
    pub fn effect(self) -> OwnerRestartEffect {
        match self {
            Self::ClaimIntent => OwnerRestartEffect::ClaimIntent,
            Self::Launch => OwnerRestartEffect::Launch,
            Self::Rollback(_) => OwnerRestartEffect::Rollback,
            Self::PreserveUnconfirmed(_) => OwnerRestartEffect::PreserveUnconfirmed,
        }
    }

    pub fn advance(self, feedback: OwnerRestartFeedback) -> OwnerRestartTransition {
        use OwnerRestartFeedback::*;
        use OwnerRestartTransition::*;
        match self {
            Self::ClaimIntent | Self::Launch => self.forward(feedback),
            Self::Rollback(Some(failed)) => Finished(OwnerRestartOutcome::Failed(failed)),
            Self::Rollback(None) => match feedback {
                Completed => Finished(OwnerRestartOutcome::Refused),
                DispatchUnconfirmed => {
                    Apply(Self::PreserveUnconfirmed(OwnerRestartEffect::Rollback))
                }
                Failed | Refused => Finished(OwnerRestartOutcome::Failed(self.effect())),
            },
            Self::PreserveUnconfirmed(failed) => {
                let cause = if feedback == Completed {
                    failed
                } else {
                    self.effect()
                };
                Finished(OwnerRestartOutcome::Failed(cause))
            }
        }
    }

    fn forward(self, feedback: OwnerRestartFeedback) -> OwnerRestartTransition {
        use OwnerRestartFeedback::*;
        use OwnerRestartTransition::*;
        match feedback {
            Completed if self == Self::ClaimIntent => Apply(Self::Launch),
            Completed => Finished(OwnerRestartOutcome::Started),
            Refused => Apply(Self::Rollback(None)),
            Failed => Apply(Self::Rollback(Some(self.effect()))),
            DispatchUnconfirmed => Apply(Self::PreserveUnconfirmed(self.effect())),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerRestartTransition {
    Apply(OwnerRestartStep),
    Finished(OwnerRestartOutcome),
}

#[cfg(test)]
mod tests {
    use super::{
        OwnerRestartEffect, OwnerRestartFeedback::*, OwnerRestartOutcome, OwnerRestartStep,
        OwnerRestartTransition::*,
    };

    #[test]
    fn launch_requires_saved_intent_and_a_refusal_restores_it_once() {
        let claim = OwnerRestartStep::ClaimIntent;
        let launch = OwnerRestartStep::Launch;
        assert_eq!(claim.advance(Completed), Apply(launch));
        assert_eq!(
            launch.advance(Completed),
            Finished(OwnerRestartOutcome::Started)
        );
        let restore = OwnerRestartStep::Rollback(None);
        assert_eq!(launch.advance(Refused), Apply(restore));
        assert_eq!(
            restore.advance(Completed),
            Finished(OwnerRestartOutcome::Refused)
        );
        assert_eq!(
            restore.advance(Failed),
            Finished(OwnerRestartOutcome::Failed(OwnerRestartEffect::Rollback))
        );
    }

    #[test]
    fn an_unconfirmed_launch_preserves_the_original_intent_and_error() {
        let launch = OwnerRestartStep::Launch;
        let hold = OwnerRestartStep::PreserveUnconfirmed(OwnerRestartEffect::Launch);
        assert_eq!(launch.advance(DispatchUnconfirmed), Apply(hold));
        assert_eq!(
            hold.advance(Completed),
            Finished(OwnerRestartOutcome::Failed(OwnerRestartEffect::Launch))
        );
    }

    #[test]
    fn failed_intent_publication_keeps_its_error_after_checked_compensation() {
        let claim = OwnerRestartStep::ClaimIntent;
        let restore = OwnerRestartStep::Rollback(Some(OwnerRestartEffect::ClaimIntent));
        assert_eq!(claim.advance(Failed), Apply(restore));
        assert_eq!(
            restore.advance(Failed),
            Finished(OwnerRestartOutcome::Failed(OwnerRestartEffect::ClaimIntent))
        );
    }
}
