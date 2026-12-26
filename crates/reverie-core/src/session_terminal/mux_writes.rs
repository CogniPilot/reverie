//! Process-local tracking of writes that may still affect a mux pane.
use std::sync::Arc;

#[derive(Clone)]
pub struct MuxWrite(Arc<()>);

impl MuxWrite {
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Default)]
pub(super) struct MuxWrites(Vec<MuxWrite>);

impl MuxWrites {
    pub(super) fn begin(&mut self) -> MuxWrite {
        let write = MuxWrite(Arc::new(()));
        self.0.push(write.clone());
        write
    }

    pub(super) fn finish(&mut self, write: &MuxWrite) {
        self.0.retain(|live| !live.same(write));
    }

    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    /// A retry can exclude its original write and its own Enter. Both remain
    /// visible to concurrent recovery and other writers.
    pub(super) fn has_other(&self, original: Option<&MuxWrite>, enter: Option<&MuxWrite>) -> bool {
        self.0.iter().any(|live| {
            !original.is_some_and(|write| live.same(write))
                && !enter.is_some_and(|write| live.same(write))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_retry_excludes_its_two_original_writes() {
        let mut writes = MuxWrites::default();
        let original = writes.begin();
        let enter = writes.begin();
        assert!(writes.active());
        assert!(!writes.has_other(Some(&original), Some(&enter)));
        assert!(writes.has_other(Some(&original), None));
        assert!(writes.has_other(None, None));

        let unrelated = writes.begin();
        assert!(writes.has_other(Some(&original), Some(&enter)));
        writes.finish(&unrelated);
        writes.finish(&original);
        assert!(!writes.has_other(Some(&original), Some(&enter)));
        assert!(writes.active());
        writes.finish(&enter);
        assert!(!writes.active());
    }

    #[test]
    fn a_stale_or_foreign_write_cannot_release_a_live_write() {
        let mut writes = MuxWrites::default();
        let old = writes.begin();
        writes.finish(&old);
        let live = writes.begin();
        let foreign = MuxWrites::default().begin();

        writes.finish(&old);
        writes.finish(&foreign);
        assert!(writes.has_other(Some(&old), Some(&foreign)));
        writes.finish(&live);
        assert!(!writes.active());
    }
}
