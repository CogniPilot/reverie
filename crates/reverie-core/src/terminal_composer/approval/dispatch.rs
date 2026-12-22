//! A prompt confers at most one answer attempt. A missing outcome holds it.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Answer {
    #[default]
    Pending,
    Dispatching,
    Answered,
    Unconfirmed,
}

impl Answer {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Dispatching => "dispatching",
            Self::Answered => "answered",
            Self::Unconfirmed => "unconfirmed",
        }
    }

    pub fn begin(&mut self) -> bool {
        if *self != Self::Pending {
            return false;
        }
        *self = Self::Dispatching;
        true
    }

    pub fn settle(&mut self, confirmed: bool) -> bool {
        let running = *self == Self::Dispatching;
        *self = if running && confirmed {
            Self::Answered
        } else {
            Self::Unconfirmed
        };
        running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completed_or_unknown_answer_cannot_be_replayed() {
        for confirmed in [true, false] {
            let mut attempt = Answer::default();
            assert!(attempt.begin());
            assert!(!attempt.begin());
            assert!(attempt.settle(confirmed));
            assert_eq!(
                attempt,
                if confirmed {
                    Answer::Answered
                } else {
                    Answer::Unconfirmed
                }
            );
            assert!(!attempt.begin());
        }
    }

    #[test]
    fn an_invalid_settlement_never_creates_answer_authority() {
        let mut attempt = Answer::default();
        assert!(!attempt.settle(true));
        assert_eq!(attempt, Answer::Unconfirmed);
        assert!(!attempt.begin());
    }
}
