use super::{Admission, Authority, Capability, Evidence, Generation};
use std::sync::Arc;

pub enum ManagedPollAdmission {
    Closed,
    Wait,
    Open(ManagedPollLease),
}

/// A long poll stays bound to the publication that accepted it, including when
/// a replacement worker reports the same generation string.
pub struct ManagedPollLease {
    instance: Arc<()>,
    epoch: u64,
    generation: Generation,
}

impl ManagedPollLease {
    pub fn generation(&self) -> &str {
        self.generation.as_str()
    }

    pub fn current(&self, authority: &Authority, live: bool, capability: Capability) -> bool {
        live && capability == Capability::Always
            && Arc::ptr_eq(&self.instance, &authority.instance)
            && self.epoch == authority.epoch
            && matches!(&authority.evidence, Evidence::Prepared(generation)
                if Arc::ptr_eq(&self.generation.0, &generation.0))
    }
}

impl Authority {
    pub fn admit_managed_poll(
        &self,
        live: bool,
        capability: Capability,
        presented: Option<&str>,
    ) -> ManagedPollAdmission {
        match (self.admit(live, capability, presented), &self.evidence) {
            (Admission::Preparing, _) => ManagedPollAdmission::Wait,
            (Admission::Current, Evidence::Prepared(generation)) => {
                ManagedPollAdmission::Open(ManagedPollLease {
                    instance: Arc::clone(&self.instance),
                    epoch: self.epoch,
                    generation: generation.clone(),
                })
            }
            _ => ManagedPollAdmission::Closed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poll_is_admitted_only_by_the_current_managed_publication() {
        let mut authority = Authority::default();
        let make_generation = || Generation::parse("same".into()).unwrap();
        authority.evidence = Evidence::Preparing(make_generation());
        assert!(matches!(
            authority.admit_managed_poll(true, Capability::Always, Some("same")),
            ManagedPollAdmission::Wait
        ));
        assert!(matches!(
            authority.admit_managed_poll(true, Capability::Always, Some("other")),
            ManagedPollAdmission::Closed
        ));
        authority.attach_verified_worker(Some(make_generation()));
        let ManagedPollAdmission::Open(original) =
            authority.admit_managed_poll(true, Capability::Always, Some("same"))
        else {
            panic!("the published worker should admit its current poll");
        };
        assert_eq!(original.generation(), "same");
        assert!(original.current(&authority, true, Capability::Always));
        assert!(!original.current(&authority, false, Capability::Always));
        assert!(!original.current(&authority, true, Capability::Supervised));

        let mut unrelated = Authority::default();
        unrelated.attach_verified_worker(Some(make_generation()));
        assert!(!original.current(&unrelated, true, Capability::Always));

        authority.attach_verified_worker(Some(make_generation()));
        assert!(!original.current(&authority, true, Capability::Always));
        assert!(matches!(
            authority.admit_managed_poll(true, Capability::Always, Some("same")),
            ManagedPollAdmission::Open(_)
        ));
    }
}
