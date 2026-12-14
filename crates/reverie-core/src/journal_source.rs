//! Classify only the citation. An employee's interpretation carries no authority.

pub enum Observation<'a> {
    Unchecked,
    Reference,
    Unavailable,
    Message {
        text: &'a [u16],
        quote: &'a [u16],
        at: f64,
        turn_at: Option<f64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Unchecked,
    Reference,
    Unavailable,
    Later,
    Mismatch,
    Match,
}

impl Observation<'_> {
    pub fn assess(self) -> Verdict {
        match self {
            Self::Unchecked => Verdict::Unchecked,
            Self::Reference => Verdict::Reference,
            Self::Unavailable => Verdict::Unavailable,
            Self::Message {
                text,
                quote,
                at,
                turn_at,
            } => {
                if turn_at.is_some_and(|turn| at > turn) {
                    Verdict::Later
                } else if quote.is_empty() || text.windows(quote.len()).any(|part| part == quote) {
                    Verdict::Match
                } else {
                    Verdict::Mismatch
                }
            }
        }
    }
}

impl Verdict {
    pub fn status(self) -> &'static str {
        if self == Self::Match {
            "checked"
        } else {
            "unverified"
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::Unchecked => "not re-checked in this view",
            Self::Reference => "a reference, not a chat message; not checked",
            Self::Unavailable => "message unavailable",
            Self::Later => "message is later than the turn",
            Self::Mismatch => "quote no longer matches",
            Self::Match => "quote matches",
        }
    }

    pub fn window_failure(self) -> bool {
        matches!(self, Self::Unavailable | Self::Later)
    }

    pub fn withhold(self, shared_with_another: bool, chat_quote: bool) -> bool {
        shared_with_another && chat_quote && self != Self::Match
    }
}

#[cfg(test)]
mod tests {
    use super::{Observation, Verdict};

    #[test]
    fn exact_code_units_and_future_messages_are_distinguished() {
        let text = &[b'a'.into(), 0xd83d, 0xde00, b'b'.into()];
        let exact = Observation::Message {
            text,
            quote: &[0xd83d],
            at: 20.0,
            turn_at: Some(20.0),
        };
        assert_eq!(exact.assess(), Verdict::Match);
        let future = Observation::Message {
            text,
            quote: &[0xd83d],
            at: 21.0,
            turn_at: Some(20.0),
        };
        assert_eq!(future.assess(), Verdict::Later);
        let different = Observation::Message {
            text,
            quote: &[0xfffd],
            at: 20.0,
            turn_at: None,
        };
        assert_eq!(different.assess(), Verdict::Mismatch);
        assert!(Verdict::Mismatch.withhold(true, true));
        assert!(!Verdict::Match.withhold(true, true));
        assert!(!Verdict::Reference.withhold(true, false));
    }
}
