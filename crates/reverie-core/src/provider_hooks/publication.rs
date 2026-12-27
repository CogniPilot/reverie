//! Denial leases for application publication across provider lifecycle changes.
use super::{Authority, Capability, HookEpoch};

/// A recovery can survive its own stopped-provider fence. A runtime
/// publication belongs only to its original epoch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PublicationScope {
    Runtime,
    Recovery,
}

/// A process-local lease. It can veto a publication, never authorize one.
pub struct Publication {
    binding: HookEpoch,
    scope: PublicationScope,
    revoked: bool,
}

/// Proof of the single stopped epoch used by an acknowledged retirement.
pub struct StoppedPublication {
    binding: HookEpoch,
}

impl Publication {
    pub(super) fn runtime(&self) -> bool {
        self.scope == PublicationScope::Runtime
    }
}

/// The account is retained for routing even after provider consent expires.
pub struct Approval {
    binding: HookEpoch,
    owner: Option<Vec<u16>>,
}

impl Approval {
    pub fn owner(&self) -> Option<&[u16]> {
        self.owner.as_deref()
    }

    pub fn same_epoch(&self, other: &Self) -> bool {
        self.binding.same(&other.binding)
    }

    pub fn current(&self, authority: &Authority, live: bool, capability: Capability) -> bool {
        self.binding.current(authority) && authority.permits_observation(live, capability)
    }
}

impl Authority {
    pub fn capture_approval(&self, live: bool, capability: Capability) -> Option<Approval> {
        self.permits_observation(live, capability)
            .then(|| Approval {
                binding: self.capture(),
                owner: self.subject.owner(),
            })
    }

    pub fn capture_publication(&self, scope: PublicationScope) -> Publication {
        Publication {
            binding: self.capture(),
            scope,
            revoked: false,
        }
    }

    pub fn publication_current(
        &self,
        publication: &mut Publication,
        transport_current: bool,
    ) -> bool {
        let same_epoch = self.epoch == publication.binding.epoch;
        let followed_stop = publication.scope == PublicationScope::Recovery
            && self.stopped_publication == Some(self.epoch)
            && publication.binding.epoch.checked_add(1) == Some(self.epoch);
        publication.revoked |= !transport_current
            || !publication.binding.selected(self)
            || !(same_epoch || followed_stop);
        !publication.revoked
    }

    pub fn fence_stopped_publication(&mut self) -> StoppedPublication {
        self.fence();
        self.stopped_publication = Some(self.epoch);
        StoppedPublication {
            binding: self.capture(),
        }
    }

    pub fn stopped_publication_current(&self, stopped: &StoppedPublication) -> bool {
        stopped.binding.current(self) && self.stopped_publication == Some(self.epoch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recovery_can_follow_the_exact_stopped_provider_fence() {
        let mut office = Authority::default();
        let mut runtime = office.capture_publication(PublicationScope::Runtime);
        let mut recovery = office.capture_publication(PublicationScope::Recovery);
        assert!(office.publication_current(&mut runtime, true));
        assert!(office.publication_current(&mut recovery, true));

        let stopped = office.fence_stopped_publication();
        assert!(office.stopped_publication_current(&stopped));
        assert!(!office.publication_current(&mut runtime, true));
        assert!(office.publication_current(&mut recovery, true));

        let mut replacement = office.capture_publication(PublicationScope::Recovery);
        let newer = office.fence_stopped_publication();
        assert!(!office.stopped_publication_current(&stopped));
        assert!(office.stopped_publication_current(&newer));
        assert!(!office.publication_current(&mut recovery, true));
        assert!(office.publication_current(&mut replacement, true));
        office.fence();
        assert!(!office.stopped_publication_current(&newer));
        assert!(!office.publication_current(&mut replacement, true));
    }

    #[test]
    fn a_refused_transport_or_another_authority_cannot_reopen_a_publication() {
        let mut office = Authority::default();
        let mut returned = office.capture_publication(PublicationScope::Recovery);
        assert!(!office.publication_current(&mut returned, false));
        let stopped = office.fence_stopped_publication();
        assert!(!office.publication_current(&mut returned, true));

        let mut other = Authority::default();
        let foreign = other.fence_stopped_publication();
        assert!(!other.stopped_publication_current(&stopped));
        assert!(!office.stopped_publication_current(&foreign));

        let mut publication = office.capture_publication(PublicationScope::Runtime);
        assert!(!other.publication_current(&mut publication, true));
        assert!(!office.publication_current(&mut publication, true));
    }
}
