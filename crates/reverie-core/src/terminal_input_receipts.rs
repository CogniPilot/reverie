//! Process-local replay protection for input sent through the Office API.
use std::{collections::VecDeque, num::NonZeroUsize, sync::Arc};
pub mod delivery;
pub mod watermarks;

/// One generation of an observed terminal subject. A successor always gets a fresh identity.
#[derive(Clone, Default)]
pub struct InputSubject(Arc<()>);

impl PartialEq for InputSubject {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for InputSubject {}

/// A private capability for updating one reservation.
pub struct InputReceiptId(Arc<()>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputEffect {
    Confirmed,
    Unconfirmed,
    TypedUnsent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputReceipt {
    Pending,
    Recorded(InputEffect),
    Held,
}

/// Result of presenting an input tag that already has a receipt or fence.
pub enum InputReplay {
    Duplicate,
    Pending,
    TypedUnsent,
    Held,
}

impl InputReceipt {
    pub fn replay(self) -> InputReplay {
        match self {
            Self::Pending => InputReplay::Pending,
            Self::Recorded(InputEffect::Confirmed) => InputReplay::Duplicate,
            Self::Recorded(InputEffect::TypedUnsent) => InputReplay::TypedUnsent,
            Self::Held | Self::Recorded(InputEffect::Unconfirmed) => InputReplay::Held,
        }
    }
}

pub struct InputIntent<'a> {
    pub owner: Option<&'a [u16]>,
    pub session: &'a [u16],
    pub key: &'a [u16],
    pub subject: &'a InputSubject,
    pub fingerprint: &'a str,
}

struct Entry {
    id: InputReceiptId,
    owner: Option<Vec<u16>>,
    session: Vec<u16>,
    key: Vec<u16>,
    subject: InputSubject,
    fingerprint: String,
    receipt: InputReceipt,
}

impl Entry {
    fn matches_subject(&self, intent: &InputIntent<'_>) -> bool {
        self.owner.as_deref() == intent.owner && self.subject == *intent.subject
    }

    fn fences(&self, intent: &InputIntent<'_>) -> bool {
        self.receipt == InputReceipt::Recorded(InputEffect::Unconfirmed)
            || (self.receipt == InputReceipt::Pending && self.subject != *intent.subject)
    }

    fn receipt(&self, intent: &InputIntent<'_>) -> InputReceipt {
        if !self.matches_subject(intent) {
            return InputReceipt::Held;
        }
        self.receipt
    }

    fn record(&mut self, next: InputEffect) {
        match self.receipt {
            InputReceipt::Held
            | InputReceipt::Recorded(InputEffect::Unconfirmed | InputEffect::TypedUnsent) => {}
            InputReceipt::Recorded(InputEffect::Confirmed) if next != InputEffect::Unconfirmed => {}
            _ => self.receipt = InputReceipt::Recorded(next),
        }
    }
}

/// Bounded replay protection. Entries with incomplete or uncertain effects cannot be evicted.
pub struct InputReceipts {
    entries: VecDeque<Entry>,
    per_owner: NonZeroUsize,
    total: NonZeroUsize,
}

impl InputReceipts {
    pub fn new(per_owner: NonZeroUsize, total: NonZeroUsize) -> Self {
        Self {
            entries: VecDeque::new(),
            per_owner,
            total,
        }
    }

    pub fn lookup(&self, intent: &InputIntent<'_>) -> Option<InputReceipt> {
        let mut session_entries = self
            .entries
            .iter()
            .filter(|entry| entry.session == intent.session);
        let matched = session_entries
            .clone()
            .find(|entry| entry.key == intent.key);
        match matched {
            Some(entry) if entry.fingerprint != intent.fingerprint => {
                return Some(InputReceipt::Held);
            }
            Some(entry)
                if entry.receipt == InputReceipt::Recorded(InputEffect::Confirmed)
                    && entry.matches_subject(intent) =>
            {
                return Some(InputReceipt::Recorded(InputEffect::Confirmed));
            }
            _ => {}
        }
        if session_entries.any(|entry| entry.fences(intent)) {
            return Some(InputReceipt::Held);
        }
        matched.map(|entry| entry.receipt(intent))
    }

    pub fn reserve(&mut self, intent: &InputIntent<'_>) -> Option<InputReceiptId> {
        if self.lookup(intent).is_some() {
            return None;
        }
        self.make_room(intent.owner)?;
        let id = InputReceiptId(Arc::default());
        self.entries.push_back(Entry {
            id: InputReceiptId(Arc::clone(&id.0)),
            owner: intent.owner.map(<[u16]>::to_vec),
            session: intent.session.into(),
            key: intent.key.into(),
            subject: intent.subject.clone(),
            fingerprint: intent.fingerprint.into(),
            receipt: InputReceipt::Pending,
        });
        Some(id)
    }

    fn make_room(&mut self, owner: Option<&[u16]>) -> Option<()> {
        let owner_full = self
            .entries
            .iter()
            .filter(|entry| entry.owner.as_deref() == owner)
            .count()
            >= self.per_owner.get();
        if owner_full || self.entries.len() >= self.total.get() {
            let disposable = self.entries.iter().position(|entry| {
                entry.receipt == InputReceipt::Recorded(InputEffect::Confirmed)
                    && (!owner_full || entry.owner.as_deref() == owner)
            })?;
            self.entries.remove(disposable);
        }
        Some(())
    }

    pub fn record(&mut self, id: &InputReceiptId, effect: InputEffect) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| Arc::ptr_eq(&entry.id.0, &id.0))
        {
            entry.record(effect);
        }
    }

    /// A retired reservation protects its original tag. It has no remaining
    /// dispatch and must not look like an active write on a successor pane.
    /// Only a released reservation allows the issuer to refund its watermark.
    pub fn close(&mut self, id: &InputReceiptId, end: delivery::ReservationEnd) -> bool {
        let Some(index) = self.entries.iter().position(|entry| {
            entry.receipt == InputReceipt::Pending && Arc::ptr_eq(&entry.id.0, &id.0)
        }) else {
            return false;
        };
        match end {
            delivery::ReservationEnd::Release => self.entries.remove(index).is_some(),
            delivery::ReservationEnd::Retire => {
                self.entries[index].receipt = InputReceipt::Held;
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> InputReceipts {
        InputReceipts::new(NonZeroUsize::new(2).unwrap(), NonZeroUsize::new(2).unwrap())
    }

    #[test]
    fn a_receipt_can_only_settle_its_original_reservation() {
        let subject = InputSubject::default();
        let request = InputIntent {
            owner: Some(&[1]),
            session: &[2],
            key: &[3],
            subject: &subject,
            fingerprint: "request",
        };
        let mut first = ledger();
        let handle = first.reserve(&request).unwrap();
        let mut second = ledger();
        let local = second.reserve(&request).unwrap();
        second.record(&handle, InputEffect::Confirmed);
        assert!(!second.close(&handle, delivery::ReservationEnd::Release));
        assert_eq!(second.lookup(&request), Some(InputReceipt::Pending));
        assert!(second.close(&local, delivery::ReservationEnd::Release));
        assert!(second.reserve(&request).is_some());
        second.record(&local, InputEffect::Confirmed);
        assert_eq!(second.lookup(&request), Some(InputReceipt::Pending));
    }

    #[test]
    fn stale_refusal_retires_just_the_original_tag_and_cannot_be_reversed() {
        use delivery::ReservationEnd;
        let first = InputSubject::default();
        let second = InputSubject::default();
        let original = InputIntent {
            owner: None,
            session: &[1],
            key: &[2],
            subject: &first,
            fingerprint: "original",
        };
        let next = InputIntent {
            subject: &second,
            key: &[3],
            ..original
        };
        let mut receipts = ledger();
        let id = receipts.reserve(&original).unwrap();
        assert_eq!(receipts.lookup(&next), Some(InputReceipt::Held));
        assert!(!receipts.close(&id, ReservationEnd::Retire));
        assert!(!receipts.close(&id, ReservationEnd::Release));
        receipts.record(&id, InputEffect::Confirmed);
        assert_eq!(receipts.lookup(&original), Some(InputReceipt::Held));
        assert_eq!(
            receipts.lookup(&InputIntent {
                subject: &second,
                ..original
            }),
            Some(InputReceipt::Held)
        );
        assert_eq!(receipts.lookup(&next), None);
        let current = receipts.reserve(&next).unwrap();
        receipts.record(&current, InputEffect::Unconfirmed);
        assert!(!receipts.close(&current, ReservationEnd::Retire));
        assert_eq!(
            receipts.lookup(&InputIntent { key: &[4], ..next }),
            Some(InputReceipt::Held)
        );
    }

    #[test]
    fn an_uncertain_effect_fences_a_new_request_without_erasing_original_confirmation() {
        let subject = InputSubject::default();
        let confirmed = InputIntent {
            owner: None,
            session: &[1],
            key: &[2],
            subject: &subject,
            fingerprint: "request",
        };
        let new_input = InputIntent {
            key: &[3],
            ..confirmed
        };
        let mut receipts = ledger();
        let first = receipts.reserve(&confirmed).unwrap();
        receipts.record(&first, InputEffect::Confirmed);
        let next = receipts.reserve(&new_input).unwrap();
        receipts.record(&next, InputEffect::Unconfirmed);
        receipts.record(&next, InputEffect::Confirmed);
        assert_eq!(receipts.lookup(&new_input), Some(InputReceipt::Held));
        assert_eq!(
            receipts.lookup(&confirmed),
            Some(InputReceipt::Recorded(InputEffect::Confirmed))
        );
        let successor = InputSubject::default();
        let same_request = InputIntent {
            subject: &successor,
            ..confirmed
        };
        assert_eq!(receipts.lookup(&same_request), Some(InputReceipt::Held));
    }
}
