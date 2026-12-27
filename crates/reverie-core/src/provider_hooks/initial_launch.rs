//! Process-local continuation of the owner-approved initial provider launch.

use super::{Authority, Publication, SessionSelection};

#[derive(Default)]
pub(super) enum InitialLaunch {
    #[default]
    Unbound,
    Pending(SessionSelection),
    Denied,
    Completed,
}

impl InitialLaunch {
    fn check(&mut self, protocol_current: bool) -> bool {
        match self {
            Self::Unbound | Self::Completed => true,
            Self::Denied => false,
            Self::Pending(selection) if protocol_current && selection.current() => true,
            Self::Pending(_) => {
                *self = Self::Denied;
                false
            }
        }
    }

    /// Only a confirmed provider dispatch can consume the pending launch.
    pub(super) fn complete(&mut self) -> bool {
        if !self.check(true) {
            return false;
        }
        if matches!(self, Self::Pending(_)) {
            *self = Self::Completed;
        }
        true
    }
}

impl Authority {
    pub fn initial_launch_bound(&self) -> bool {
        !matches!(self.initial_launch, InitialLaunch::Unbound)
    }

    pub fn bind_initial_launch(&mut self, original: &mut Publication) -> bool {
        if self.initial_launch_bound()
            || !original.runtime()
            || !self.publication_current(original, true)
        {
            return false;
        }
        self.initial_launch = InitialLaunch::Pending(self.subject.select());
        true
    }

    pub fn check_initial_launch(&mut self, protocol_current: bool) -> bool {
        self.initial_launch.check(protocol_current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_hooks::PublicationScope::{Recovery, Runtime};

    #[test]
    fn the_original_runtime_must_survive_the_external_protocol_check() {
        let mut authority = Authority::default();
        let mut foreign = Authority::default().capture_publication(Runtime);
        let mut original = authority.capture_publication(Runtime);
        authority.fence();
        assert!(!authority.bind_initial_launch(&mut original));
        assert!(!authority.bind_initial_launch(&mut foreign));
        let mut recovery = authority.capture_publication(Recovery);
        assert!(!authority.bind_initial_launch(&mut recovery));
        assert!(!authority.initial_launch_bound());
    }

    #[test]
    fn protocol_denial_sticks_and_only_confirmed_settlement_releases_the_rule() {
        for confirmed in [false, true] {
            let mut authority = Authority::default();
            let mut original = authority.capture_publication(Runtime);
            assert!(authority.bind_initial_launch(&mut original));
            assert!(authority.check_initial_launch(true));
            if confirmed {
                assert!(authority.initial_launch.complete());
            }
            assert_eq!(authority.check_initial_launch(false), confirmed);
            assert_eq!(authority.check_initial_launch(true), confirmed);
            assert_eq!(authority.initial_launch.complete(), confirmed);
            assert!(!authority.bind_initial_launch(&mut original));
        }
    }
}
