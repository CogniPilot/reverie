//! Process-local continuation of the owner-approved initial provider launch.

use super::Authority;

/// The live identity supplied at settlement after checking the launch protocol.
pub struct InitialLaunchSubject<'a> {
    pub mode: &'a [u16],
    pub owner: Option<&'a [u16]>,
}

#[derive(Default)]
pub(super) enum InitialLaunch {
    #[default]
    Unbound,
    Pending {
        mode: Vec<u16>,
        owner: Option<Vec<u16>>,
    },
    Denied,
    Completed,
}

impl InitialLaunch {
    pub(super) fn bound(&self) -> bool {
        !matches!(self, Self::Unbound)
    }

    pub(super) fn bind(&mut self, mode: Vec<u16>, owner: Option<Vec<u16>>) -> bool {
        if self.bound() {
            return false;
        }
        *self = Self::Pending { mode, owner };
        true
    }

    pub(super) fn check(
        &mut self,
        mode: &[u16],
        owner: Option<&[u16]>,
        protocol_current: bool,
    ) -> bool {
        match self {
            Self::Unbound | Self::Completed => true,
            Self::Denied => false,
            Self::Pending {
                mode: original,
                owner: expected,
            } if protocol_current
                && original.as_slice() == mode
                && expected.as_deref() == owner =>
            {
                true
            }
            Self::Pending { .. } => {
                *self = Self::Denied;
                false
            }
        }
    }

    /// Consume the original binding as part of confirmed provider settlement.
    pub(super) fn complete(&mut self, subject: Option<InitialLaunchSubject<'_>>) -> bool {
        if matches!(self, Self::Pending { .. }) {
            if !subject.is_some_and(|subject| self.check(subject.mode, subject.owner, true)) {
                return false;
            }
            *self = Self::Completed;
        }
        !matches!(self, Self::Denied)
    }
}

impl Authority {
    pub fn initial_launch_bound(&self) -> bool {
        self.initial_launch.bound()
    }

    pub fn bind_initial_launch(&mut self, mode: Vec<u16>, owner: Option<Vec<u16>>) -> bool {
        self.initial_launch.bind(mode, owner)
    }

    pub fn check_initial_launch(
        &mut self,
        mode: &[u16],
        owner: Option<&[u16]>,
        protocol_current: bool,
    ) -> bool {
        self.initial_launch.check(mode, owner, protocol_current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_observed_owner_or_protocol_change_permanently_denies_the_launch() {
        for (owner, protocol) in [(Some(&[2][..]), true), (Some(&[0xd800][..]), false)] {
            let mut launch = InitialLaunch::default();
            assert!(launch.bind(vec![1], Some(vec![0xd800])));
            assert!(launch.check(&[1], Some(&[0xd800]), true));
            assert!(!launch.check(&[1], owner, protocol));
            assert!(!launch.check(&[1], Some(&[0xd800]), true));
            assert!(!launch.complete(Some(InitialLaunchSubject {
                mode: &[1],
                owner: Some(&[0xd800])
            })));
            assert!(!launch.bind(vec![1], Some(vec![0xd800])));
        }
    }

    #[test]
    fn a_confirmed_launch_releases_the_rule_but_not_the_one_time_binding() {
        let mut launch = InitialLaunch::default();
        assert!(launch.complete(None));
        assert!(launch.bind(vec![1], None));
        assert!(launch.check(&[1], None, true));
        assert!(!launch.complete(None));
        assert!(launch.complete(Some(InitialLaunchSubject {
            mode: &[1],
            owner: None
        })));
        assert!(launch.check(&[2], Some(&[3]), false));
        assert!(!launch.bind(vec![2], Some(vec![3])));
    }
}
