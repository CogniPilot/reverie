//! Exact-message read authorization and one-use acknowledgement receipts.
use std::collections::HashMap;

const MAX_RECEIPTS: usize = 256;
const VALID_FOR_MS: f64 = 60_000.;

#[derive(PartialEq)]
pub struct Scope {
    pub session: Vec<u16>,
    pub room: Vec<u16>,
    pub message: Vec<u16>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pid {
    Absent,
    Stopped,
    Running(f64),
}

pub fn exact_visible(
    session: Pid,
    session_owner: Option<&[u16]>,
    room_owner: Option<&[u16]>,
    member: bool,
) -> bool {
    session != Pid::Stopped && session_owner == room_owner && member
}

pub struct Binding<T> {
    pub instance: T,
    pub pid: Pid,
    pub employee: Option<Vec<u16>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ReadUse {
    Notice,
    BeginAck,
    FinishAck,
}

pub struct Receipt<T> {
    scope: Scope,
    pub binding: Binding<T>,
    digest: [u8; 32],
    deadline: f64,
    acknowledging: bool,
}

impl<T> Receipt<T> {
    pub fn new(scope: Scope, binding: Binding<T>, digest: [u8; 32], now: f64) -> Self {
        Self {
            scope,
            binding,
            digest,
            deadline: now + VALID_FOR_MS,
            acknowledging: false,
        }
    }

    pub fn same_version(&self, digest: [u8; 32], now: f64) -> bool {
        self.deadline > now && self.digest == digest
    }
}

pub struct Receipts<T> {
    entries: HashMap<String, Receipt<T>>,
}

impl<T> Default for Receipts<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<T> Receipts<T> {
    pub fn expire(&mut self, now: f64) -> impl Iterator<Item = Receipt<T>> + '_ {
        self.entries
            .extract_if(move |_, receipt| receipt.deadline <= now && !receipt.acknowledging)
            .map(|(_, receipt)| receipt)
    }

    pub fn has_capacity(&self) -> bool {
        self.entries.len() < MAX_RECEIPTS
    }

    pub fn insert<E>(
        &mut self,
        token: String,
        build: impl FnOnce() -> Result<Receipt<T>, E>,
    ) -> Result<bool, E> {
        if !self.has_capacity() {
            return Ok(false);
        }
        match self.entries.entry(token) {
            std::collections::hash_map::Entry::Occupied(_) => Ok(false),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(build()?);
                Ok(true)
            }
        }
    }

    pub fn get(
        &self,
        token: &str,
        scope: &Scope,
        now: f64,
        use_as: ReadUse,
    ) -> Option<&Receipt<T>> {
        self.entries.get(token).filter(|receipt| {
            receipt.scope == *scope
                && (receipt.acknowledging == (use_as == ReadUse::FinishAck))
                && (receipt.deadline > now || use_as == ReadUse::FinishAck)
        })
    }

    pub fn begin_ack(&mut self, token: &str) -> bool {
        if let Some(receipt) = self
            .entries
            .get_mut(token)
            .filter(|entry| !entry.acknowledging)
        {
            receipt.acknowledging = true;
            return true;
        }
        false
    }

    pub fn finish_ack(&mut self, token: &str) -> Option<Receipt<T>> {
        self.entries
            .get(token)
            .is_some_and(|entry| entry.acknowledging)
            .then(|| self.entries.remove(token))
            .flatten()
    }

    pub fn into_receipts(self) -> impl Iterator<Item = Receipt<T>> {
        self.entries.into_values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(message: u16) -> Scope {
        Scope {
            session: vec![1],
            room: vec![2],
            message: vec![message],
        }
    }

    fn receipt(message: u16) -> Receipt<()> {
        Receipt::new(
            scope(message),
            Binding {
                instance: (),
                pid: Pid::Running(1.),
                employee: None,
            },
            [0; 32],
            0.,
        )
    }

    #[test]
    fn consuming_an_acknowledgement_hides_it_from_notices_and_replays() {
        let mut receipts = Receipts::default();
        assert!(
            receipts
                .insert("read".to_owned(), || Ok::<_, ()>(receipt(3)))
                .unwrap()
        );
        assert!(
            receipts
                .get("read", &scope(3), 1., ReadUse::Notice)
                .is_some()
        );
        assert!(
            receipts
                .get("read", &scope(2), 1., ReadUse::Notice)
                .is_none()
        );
        assert!(receipts.begin_ack("read"));
        assert!(
            receipts
                .get("read", &scope(3), 1., ReadUse::Notice)
                .is_none()
        );
        assert!(!receipts.begin_ack("read"));
        let pending = receipts
            .get("read", &scope(3), 60_000., ReadUse::FinishAck)
            .unwrap();
        assert!(!pending.same_version([0; 32], 60_000.));
        assert!(pending.same_version([0; 32], 59_999.));
        assert!(!pending.same_version([1; 32], 59_999.));
        assert!(receipts.finish_ack("read").is_some());
        assert!(receipts.finish_ack("read").is_none());
    }

    #[test]
    fn bounds_receipts_and_releases_expired_unused_reads() {
        let mut receipts = Receipts::default();
        for id in 0..MAX_RECEIPTS {
            assert!(
                receipts
                    .insert(id.to_string(), || Ok::<_, ()>(receipt(3)))
                    .unwrap()
            );
        }
        assert!(!receipts.has_capacity());
        assert!(
            !receipts
                .insert("extra".to_owned(), || Ok::<_, ()>(receipt(3)))
                .unwrap()
        );
        assert!(receipts.begin_ack("0"));
        assert_eq!(receipts.expire(60_000.).count(), MAX_RECEIPTS - 1);
        assert!(receipts.finish_ack("0").is_some());
        assert_eq!(receipts.into_receipts().count(), 0);
    }
}
