//! Denial leases for application publication across provider lifecycle changes.
use super::Authority;
use std::sync::Arc;

/// A recovery can survive its own stopped-provider fence. A runtime
/// publication belongs only to its original epoch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PublicationScope {
    Runtime,
    Recovery,
}

/// A process-local lease. It can veto a publication, never authorize one.
pub struct Publication {
    instance: Arc<()>,
    epoch: u64,
    scope: PublicationScope,
    revoked: bool,
}

/// Proof of the single stopped epoch used by an acknowledged retirement.
pub struct StoppedPublication {
    instance: Arc<()>,
    epoch: u64,
}

impl Authority {
    pub fn capture_publication(&self, scope: PublicationScope) -> Publication {
        Publication {
            instance: Arc::clone(&self.instance),
            epoch: self.epoch,
            scope,
            revoked: false,
        }
    }

    pub fn publication_current(
        &self,
        publication: &mut Publication,
        transport_current: bool,
    ) -> bool {
        let same_epoch = self.epoch == publication.epoch;
        let followed_stop = publication.scope == PublicationScope::Recovery
            && self.stopped_publication == Some(self.epoch)
            && publication.epoch.checked_add(1) == Some(self.epoch);
        publication.revoked |= !transport_current
            || !Arc::ptr_eq(&self.instance, &publication.instance)
            || !(same_epoch || followed_stop);
        !publication.revoked
    }

    pub fn fence_stopped_publication(&mut self) -> StoppedPublication {
        self.fence();
        self.stopped_publication = Some(self.epoch);
        StoppedPublication {
            instance: Arc::clone(&self.instance),
            epoch: self.epoch,
        }
    }

    pub fn stopped_publication_current(&self, stopped: &StoppedPublication) -> bool {
        Arc::ptr_eq(&self.instance, &stopped.instance)
            && self.epoch == stopped.epoch
            && self.stopped_publication == Some(stopped.epoch)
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
