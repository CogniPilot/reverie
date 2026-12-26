//! The original tmux input attempt can own several native effects.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Unissued,
    Issued,
    Unconfirmed,
    Settled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttemptError {
    Unconfirmed,
    AuthorityChanged,
    Repeated,
    Unissued,
}

#[derive(Default)]
pub struct InputAttempt {
    phase: Phase,
}

impl InputAttempt {
    pub fn continuing(&self) -> bool {
        matches!(self.phase, Phase::Unissued | Phase::Issued)
    }

    pub fn before_effect(&mut self) -> Result<(), AttemptError> {
        match self.phase {
            Phase::Unconfirmed => Err(AttemptError::Unconfirmed),
            Phase::Settled => Err(AttemptError::Repeated),
            _ => {
                self.phase = Phase::Issued;
                Ok(())
            }
        }
    }

    pub fn fail(&mut self) -> bool {
        if matches!(self.phase, Phase::Issued | Phase::Unconfirmed) {
            self.phase = Phase::Unconfirmed;
            true
        } else {
            false
        }
    }

    pub fn finish(&mut self, accepted: bool, authorized: bool) -> Result<bool, AttemptError> {
        match self.phase {
            Phase::Unconfirmed => Err(AttemptError::Unconfirmed),
            Phase::Settled => Err(AttemptError::Repeated),
            Phase::Issued if !accepted || !authorized => self.changed(),
            _ => {
                self.phase = Phase::Settled;
                Ok(accepted)
            }
        }
    }

    pub fn finish_typed_unsent(&mut self, authorized: bool) -> Result<bool, AttemptError> {
        match self.phase {
            Phase::Unconfirmed => Err(AttemptError::Unconfirmed),
            Phase::Issued if !authorized => self.changed(),
            Phase::Issued => {
                self.phase = Phase::Settled;
                Ok(false)
            }
            _ => Err(AttemptError::Unissued),
        }
    }

    fn changed(&mut self) -> Result<bool, AttemptError> {
        self.phase = Phase::Unconfirmed;
        Err(AttemptError::AuthorityChanged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusal_before_issue_and_uncertainty_after_issue_are_distinct() {
        let mut attempt = InputAttempt::default();
        assert!(!attempt.fail());
        assert_eq!(attempt.finish(false, false), Ok(false));
        assert_eq!(attempt.before_effect(), Err(AttemptError::Repeated));
        let mut attempt = InputAttempt::default();
        attempt.before_effect().unwrap();
        attempt.before_effect().unwrap();
        assert_eq!(
            attempt.finish_typed_unsent(false),
            Err(AttemptError::AuthorityChanged)
        );
        assert!(attempt.fail());
        assert!(!attempt.continuing());
        assert_eq!(attempt.finish(true, true), Err(AttemptError::Unconfirmed));
    }
}
