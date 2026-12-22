//! One launch can consume one durable publication. The writer supplies its
//! original acknowledgement and the adapter supplies current observations.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Staged,
    Refused,
    Preparing,
    Armed,
    Claimed,
    Returned,
    Held,
    RetiredUnused,
    RetiredStopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    Binding,
    PreparationAttempted,
    MissingAcknowledgement,
    MissingClaim,
    RecipeChanged,
    WriterProof,
    ClaimProof,
    Changed,
    Refused,
    Stopped,
    RetiredUnused,
    UnusedRetirement,
    StoppedRetirement,
}

impl Denial {
    pub fn message(self) -> &'static str {
        match self {
            Self::Binding => "Provider execution does not belong to the original Session",
            Self::PreparationAttempted => "Provider launch preparation was already attempted",
            Self::MissingAcknowledgement => "Acknowledged original provider intent required",
            Self::MissingClaim => "Original provider dispatch receipt was not consumed",
            Self::RecipeChanged => "Original provider execution changed",
            Self::WriterProof => "Canonical durable provider acknowledgement required",
            Self::ClaimProof => "Original one-use durable provider acknowledgement required",
            Self::Changed => "Original provider launch configuration or authority changed",
            Self::Refused => "Original provider launch was refused before preparation",
            Self::Stopped => "Original native provider launch was stopped",
            Self::RetiredUnused => "Original unused provider launch was retired",
            Self::UnusedRetirement => "Original never-claimed writer acknowledgement required",
            Self::StoppedRetirement => "Original stopped writer acknowledgement required",
        }
    }
}

#[derive(Default)]
pub struct Publication {
    phase: Phase,
    recipe: Option<[u8; 32]>,
}

impl Publication {
    pub fn check_open(&self) -> Result<(), Denial> {
        match self.phase {
            Phase::Refused => Err(Denial::Refused),
            Phase::Held => Err(Denial::Changed),
            Phase::RetiredStopped => Err(Denial::Stopped),
            Phase::RetiredUnused => Err(Denial::RetiredUnused),
            _ => Ok(()),
        }
    }

    pub fn check_current(&mut self, current: bool) -> Result<(), Denial> {
        self.check_open()?;
        if current {
            return Ok(());
        }
        self.phase = match self.phase {
            Phase::Staged => Phase::Refused,
            _ => Phase::Held,
        };
        Err(Denial::Changed)
    }

    pub fn check_binding(&mut self, bound: bool) -> Result<(), Denial> {
        if bound {
            return Ok(());
        }
        self.phase = Phase::Held;
        Err(Denial::Binding)
    }

    pub fn check_staged(&self) -> Result<(), Denial> {
        (self.phase == Phase::Staged)
            .then_some(())
            .ok_or(Denial::PreparationAttempted)
    }

    pub fn prepare(&mut self, recipe: [u8; 32]) -> Result<(), Denial> {
        self.check_staged()?;
        self.recipe = Some(recipe);
        self.phase = Phase::Preparing;
        Ok(())
    }

    pub fn acknowledge(&mut self, confirmed: bool) -> Result<(), Denial> {
        if self.phase != Phase::Preparing || !confirmed {
            self.fail_preparation();
            return Err(Denial::WriterProof);
        }
        self.phase = Phase::Armed;
        Ok(())
    }

    pub fn fail_preparation(&mut self) {
        self.phase = Phase::Held;
    }

    pub fn check_armed(&self) -> Result<(), Denial> {
        (self.phase == Phase::Armed)
            .then_some(())
            .ok_or(Denial::MissingAcknowledgement)
    }

    pub fn claim(&mut self, consumed: bool) -> Result<(), Denial> {
        self.check_armed()?;
        if !consumed {
            self.phase = Phase::Held;
            return Err(Denial::ClaimProof);
        }
        self.phase = Phase::Claimed;
        Ok(())
    }

    pub fn require_claimed(&self, recipe: [u8; 32]) -> Result<(), Denial> {
        if self.recipe != Some(recipe) {
            return Err(Denial::RecipeChanged);
        }
        (self.phase == Phase::Claimed)
            .then_some(())
            .ok_or(Denial::MissingClaim)
    }

    pub fn claimed(&self) -> bool {
        self.phase == Phase::Claimed
    }

    pub fn fenced(&self) -> bool {
        !matches!(self.phase, Phase::Staged | Phase::Refused)
    }

    pub fn returned(&self) -> bool {
        self.phase == Phase::Returned
    }

    pub fn settle(&mut self, returned: bool) {
        self.phase = match self.phase {
            Phase::Staged | Phase::Refused => Phase::Refused,
            Phase::RetiredUnused | Phase::RetiredStopped => self.phase,
            Phase::Claimed if returned => Phase::Returned,
            _ => Phase::Held,
        };
    }

    pub fn retire_unused(&mut self, acknowledged: bool) -> Result<(), Denial> {
        if !acknowledged {
            return Err(Denial::UnusedRetirement);
        }
        self.phase = Phase::RetiredUnused;
        Ok(())
    }

    pub fn retire_stopped(&mut self, acknowledged: bool) -> Result<(), Denial> {
        if !acknowledged {
            return Err(Denial::StoppedRetirement);
        }
        self.phase = Phase::RetiredStopped;
        Ok(())
    }

    pub fn retired_stopped(&self) -> bool {
        self.phase == Phase::RetiredStopped
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum WriterPhase {
    #[default]
    Issued,
    Prepared,
    Consumed,
    RetiredUnused,
}

pub enum WriterCheck {
    Prepare,
    Claim,
    Unused,
    RetireUnused,
}

/// Created and retained by the canonical writer. The caller still has to
/// identify the original operation, session, and durable row before using it.
#[derive(Default)]
pub struct Acknowledgement(WriterPhase);

impl Acknowledgement {
    pub fn verify(&mut self, check: WriterCheck, current: bool) -> bool {
        self.0 = match (check, self.0) {
            (WriterCheck::Unused, WriterPhase::Prepared) => return true,
            (WriterCheck::RetireUnused, WriterPhase::Prepared) => WriterPhase::RetiredUnused,
            (WriterCheck::Prepare, WriterPhase::Issued) if current => WriterPhase::Prepared,
            (WriterCheck::Claim, WriterPhase::Prepared) if current => WriterPhase::Consumed,
            _ => return false,
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_claim_requires_one_acknowledgement_and_the_original_recipe() {
        let mut publication = Publication::default();
        let mut acknowledgement = Acknowledgement::default();
        let recipe = [42; 32];
        assert_eq!(publication.claim(true), Err(Denial::MissingAcknowledgement));
        publication.prepare(recipe).unwrap();
        publication
            .acknowledge(acknowledgement.verify(WriterCheck::Prepare, true))
            .unwrap();
        assert_eq!(
            publication.require_claimed(recipe),
            Err(Denial::MissingClaim)
        );
        publication
            .claim(acknowledgement.verify(WriterCheck::Claim, true))
            .unwrap();
        assert_eq!(
            publication.require_claimed([0; 32]),
            Err(Denial::RecipeChanged)
        );
        publication.require_claimed(recipe).unwrap();
        assert!(!acknowledgement.verify(WriterCheck::Claim, true));
        assert!(!acknowledgement.verify(WriterCheck::Unused, false));
        publication.settle(true);
        assert!(publication.returned());
        assert_eq!(
            publication.require_claimed(recipe),
            Err(Denial::MissingClaim)
        );
    }

    #[test]
    fn stale_preparation_keeps_a_fence_and_can_retire_only_with_original_proof() {
        let mut publication = Publication::default();
        let mut acknowledgement = Acknowledgement::default();
        publication.prepare([42; 32]).unwrap();
        publication
            .acknowledge(acknowledgement.verify(WriterCheck::Prepare, true))
            .unwrap();
        assert_eq!(publication.check_current(false), Err(Denial::Changed));
        publication.settle(true);
        assert!(publication.fenced());
        assert!(!acknowledgement.verify(WriterCheck::Claim, false));
        assert!(acknowledgement.verify(WriterCheck::Unused, false));
        assert_eq!(
            publication.retire_unused(false),
            Err(Denial::UnusedRetirement)
        );
        publication
            .retire_unused(acknowledgement.verify(WriterCheck::RetireUnused, false))
            .unwrap();
        assert!(!acknowledgement.verify(WriterCheck::Unused, true));
        assert_eq!(publication.check_current(true), Err(Denial::RetiredUnused));
    }

    #[test]
    fn refusal_before_preparation_never_fences_or_becomes_reusable() {
        let mut publication = Publication::default();
        assert_eq!(publication.check_current(false), Err(Denial::Changed));
        publication.settle(true);
        assert!(!publication.fenced());
        assert_eq!(publication.check_current(true), Err(Denial::Refused));
        assert_eq!(
            publication.prepare([42; 32]),
            Err(Denial::PreparationAttempted)
        );
    }
}
