//! Settlement rules shared by the Office input transports.
mod attempt;
pub use attempt::{AttemptError, InputAttempt};

use super::InputEffect;

/// A printable prompt and one Enter use mux input so a paste cannot consume the Enter.
pub fn plain_prompt(input: &[u16]) -> bool {
    input.strip_suffix(&[13]).is_some_and(printable_text)
}

pub fn printable_text(text: &[u16]) -> bool {
    !text.is_empty() && text.iter().all(|unit| !matches!(unit, 0..=31 | 127..=159))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputPath {
    Mux,
    Raw,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Reserved,
    InFlight(InputPath),
    Refused(InputPath),
    Held,
    Released,
    Recorded(InputEffect),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteFault {
    PreviousUncertainty,
    DispatchChanged,
    AuthorityChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReservationEnd {
    Release,
    Retire,
}

impl ReservationEnd {
    fn for_subject(current: bool) -> Self {
        if current { Self::Release } else { Self::Retire }
    }
}

/// A single original input reservation. Only a definite mux refusal permits a raw fallback.
#[derive(Default)]
pub struct InputDelivery {
    phase: Phase,
}

impl InputDelivery {
    pub fn state(&self) -> &'static str {
        match self.phase {
            Phase::Reserved => "reserved",
            Phase::InFlight(_) => "in-flight",
            Phase::Refused(_) => "refused",
            Phase::Held => "held",
            Phase::Released => "released",
            Phase::Recorded(InputEffect::Confirmed) => "confirmed",
            Phase::Recorded(InputEffect::TypedUnsent) => "typed-unsent",
            Phase::Recorded(InputEffect::Unconfirmed) => "unconfirmed",
        }
    }

    pub fn admitted(&self) -> bool {
        matches!(
            self.phase,
            Phase::InFlight(_) | Phase::Recorded(InputEffect::Confirmed)
        )
    }

    pub fn pending(&self) -> bool {
        matches!(self.phase, Phase::Reserved | Phase::InFlight(_))
    }

    fn can_start(&self, path: InputPath) -> bool {
        matches!(self.phase, Phase::Reserved)
            || (path == InputPath::Raw && self.phase == Phase::Refused(InputPath::Mux))
    }

    pub fn start(&mut self, path: InputPath) -> bool {
        if !self.can_start(path) {
            return false;
        }
        self.phase = Phase::InFlight(path);
        true
    }

    pub fn needs_confirmation(&self, path: InputPath, delivered: bool, typed_unsent: bool) -> bool {
        self.phase == Phase::InFlight(path) && delivered && !typed_unsent
    }

    pub fn settle(
        &mut self,
        path: InputPath,
        delivered: bool,
        typed_unsent: bool,
        authorized: bool,
    ) -> Result<bool, WriteFault> {
        let outcome = self.outcome(path, delivered, typed_unsent, authorized);
        self.phase = match outcome {
            Ok(phase) => phase,
            Err(_) => Phase::Recorded(InputEffect::Unconfirmed),
        };
        outcome.map(|phase| phase == Phase::Recorded(InputEffect::Confirmed))
    }

    fn outcome(
        &self,
        path: InputPath,
        delivered: bool,
        typed_unsent: bool,
        authorized: bool,
    ) -> Result<Phase, WriteFault> {
        match self.phase {
            Phase::Recorded(InputEffect::Unconfirmed) => Err(WriteFault::PreviousUncertainty),
            Phase::InFlight(original) if original == path => {
                match (typed_unsent, delivered, authorized) {
                    (true, _, _) => Ok(Phase::Recorded(InputEffect::TypedUnsent)),
                    (_, false, _) => Ok(Phase::Refused(path)),
                    (_, true, true) => Ok(Phase::Recorded(InputEffect::Confirmed)),
                    (_, true, false) => Err(WriteFault::AuthorityChanged),
                }
            }
            _ => Err(WriteFault::DispatchChanged),
        }
    }

    pub fn unconfirmed(&mut self) {
        self.phase = Phase::Recorded(InputEffect::Unconfirmed);
    }

    pub fn can_refuse(&self) -> bool {
        matches!(self.phase, Phase::Reserved | Phase::Refused(_))
    }

    /// Only a definite refusal on the original subject may refund its watermark.
    pub fn refuse(&mut self, current: bool) -> Option<ReservationEnd> {
        if !self.can_refuse() {
            return None;
        }
        self.phase = if current {
            Phase::Released
        } else {
            Phase::Held
        };
        Some(ReservationEnd::for_subject(current))
    }

    /// The attached terminal owns recovery. Never permit a raw fallback or
    /// refund a sequence when the original dispatch may have taken effect.
    pub fn attachment_held(&mut self, path: InputPath, current: bool) -> Option<ReservationEnd> {
        if self.phase != Phase::InFlight(path) {
            return None;
        }
        self.phase = Phase::Held;
        Some(ReservationEnd::for_subject(current))
    }

    pub fn effect(&self) -> Option<InputEffect> {
        match self.phase {
            Phase::Recorded(effect) => Some(effect),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_definite_mux_refusal_permits_raw_fallback() {
        let mut delivery = InputDelivery::default();
        assert!(delivery.start(InputPath::Mux));
        assert!(!delivery.start(InputPath::Raw));
        assert_eq!(delivery.refuse(true), None);
        assert_eq!(
            delivery.settle(InputPath::Mux, false, false, false),
            Ok(false)
        );
        assert!(!delivery.start(InputPath::Mux));
        assert!(delivery.start(InputPath::Raw));
        assert_eq!(
            delivery.settle(InputPath::Raw, true, false, false),
            Err(WriteFault::AuthorityChanged)
        );
        assert_eq!(delivery.effect(), Some(InputEffect::Unconfirmed));
        assert!(!delivery.can_refuse());
    }

    #[test]
    fn only_the_original_native_path_can_hand_off_recovery() {
        for (current, expected) in [
            (false, ReservationEnd::Retire),
            (true, ReservationEnd::Release),
        ] {
            let mut delivery = InputDelivery::default();
            assert_eq!(delivery.attachment_held(InputPath::Mux, current), None);
            assert!(delivery.start(InputPath::Mux));
            assert!(!delivery.start(InputPath::Mux));
            assert!(!delivery.start(InputPath::Raw));
            assert_eq!(delivery.attachment_held(InputPath::Raw, current), None);
            assert_eq!(
                delivery.attachment_held(InputPath::Mux, current),
                Some(expected)
            );
            assert_eq!(delivery.attachment_held(InputPath::Mux, current), None);
            assert_eq!(delivery.state(), "held");
            assert!(!delivery.start(InputPath::Raw));
            assert_eq!(delivery.refuse(true), None);
            let mut unsent = InputDelivery::default();
            assert_eq!(unsent.refuse(current), Some(expected));
            assert_eq!(unsent.refuse(true), None);
        }
    }

    #[test]
    fn typed_unsent_never_confirms_or_reopens_delivery() {
        let mut delivery = InputDelivery::default();
        assert!(delivery.start(InputPath::Mux));
        assert!(!delivery.needs_confirmation(InputPath::Mux, true, true));
        assert_eq!(
            delivery.settle(InputPath::Mux, true, true, false),
            Ok(false)
        );
        assert_eq!(delivery.effect(), Some(InputEffect::TypedUnsent));
        assert_eq!(delivery.refuse(true), None);
    }
}
