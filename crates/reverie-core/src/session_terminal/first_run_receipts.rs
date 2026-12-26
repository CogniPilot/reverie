//! Sequential first-run pane reads and their one-use key receipts.

#[derive(Clone, Copy)]
struct Key {
    id: u32,
    screen: &'static str,
}

#[derive(Clone, Copy)]
enum Pending {
    Read(u32),
    Selected(Key),
    Writing(Key),
}

#[derive(Default)]
pub struct FirstRunReceipts {
    sequence: u32,
    pending: Option<Pending>,
}

impl FirstRunReceipts {
    /// Timer and read IDs share one sequence and are never reused after rearm.
    pub fn next_id(&mut self) -> Option<u32> {
        self.sequence = self.sequence.checked_add(1)?;
        Some(self.sequence)
    }

    pub fn claim_read(&mut self) -> Option<u32> {
        if self.pending.is_some() {
            return None;
        }
        let id = self.next_id()?;
        self.pending = Some(Pending::Read(id));
        Some(id)
    }

    pub fn read_current(&self, id: u32) -> bool {
        matches!(self.pending, Some(Pending::Read(current)) if id == current)
    }

    pub fn discard_read(&mut self, id: u32) {
        if self.read_current(id) {
            self.clear();
        }
    }

    pub fn select_key(&mut self, id: u32, screen: &'static str) -> bool {
        if !self.read_current(id) {
            return false;
        }
        self.pending = Some(Pending::Selected(Key { id, screen }));
        true
    }

    pub fn claim_key(&mut self, id: u32) -> bool {
        let Some(Pending::Selected(key)) = self.pending else {
            return false;
        };
        if key.id != id {
            return false;
        }
        self.pending = Some(Pending::Writing(key));
        true
    }

    pub fn key_current(&self, id: u32) -> bool {
        matches!(self.pending, Some(Pending::Writing(key)) if key.id == id)
    }

    pub fn finish_key(&mut self, id: u32) -> Option<&'static str> {
        let Some(Pending::Writing(key)) = self.pending else {
            return None;
        };
        if key.id != id {
            return None;
        }
        self.clear();
        Some(key.screen)
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_requires_a_read_and_excludes_another_while_pending() {
        let mut receipts = FirstRunReceipts::default();
        let read = receipts.claim_read().unwrap();
        assert!(!receipts.claim_key(read));
        assert!(receipts.select_key(read, "trust"));
        assert!(!receipts.select_key(read, "theme"));
        assert_eq!(receipts.finish_key(read), None);
        assert_eq!(receipts.claim_read(), None);
        assert!(receipts.claim_key(read));
        assert!(receipts.key_current(read));
        assert!(!receipts.claim_key(read));
        receipts.discard_read(read);
        assert_eq!(receipts.claim_read(), None);
        assert_eq!(receipts.finish_key(read), Some("trust"));
        assert_eq!(receipts.finish_key(read), None);
        assert!(receipts.claim_read().is_some());
    }

    #[test]
    fn a_stale_key_receipt_cannot_claim_or_finish_the_rearmed_scan() {
        let mut receipts = FirstRunReceipts::default();
        let first_timer = receipts.next_id().unwrap();
        let old = receipts.claim_read().unwrap();
        assert!(receipts.select_key(old, "trust"));
        assert!(receipts.claim_key(old));
        receipts.clear();
        assert!(!receipts.key_current(old));
        let newer_timer = receipts.next_id().unwrap();
        let new = receipts.claim_read().unwrap();
        assert!(first_timer < old && old < newer_timer && newer_timer < new);
        assert!(!receipts.select_key(old, "trust"));
        assert!(!receipts.claim_key(old));
        assert!(receipts.select_key(new, "trust"));
        assert!(receipts.claim_key(new));
        assert!(!receipts.key_current(old));
        assert_eq!(receipts.finish_key(old), None);
        assert_eq!(receipts.claim_read(), None);
        assert_eq!(receipts.finish_key(new), Some("trust"));
    }
}
