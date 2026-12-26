//! Borrow the current membership for the stopped session's upload handoff.
//! No other registration can be admitted until this borrow ends.
use super::{CleanupPhase, LiveSessions, SessionCleanup};

pub struct UploadRetirement<'a> {
    live: &'a LiveSessions,
    closing: &'a [u16],
    slot: u32,
}

impl LiveSessions {
    /// Only the file-removal turn may hand off workspace files, once. Merely
    /// starting a kill must not disqualify a sibling whose stop may still fail.
    pub fn take_upload_retirement<'a>(
        &'a mut self,
        claim: &'a SessionCleanup,
    ) -> Option<UploadRetirement<'a>> {
        if self.cleanup_phase(claim)? != &CleanupPhase::Pending {
            return None;
        }
        let slot = self.get(&claim.id)?;
        let cleanup = self.cleanup.detail_mut(&claim.id)?;
        if !cleanup.killing || !cleanup.removal.as_mut()?.release_uploads() {
            return None;
        }
        Some(UploadRetirement {
            live: self,
            closing: &claim.id,
            slot,
        })
    }
}

impl UploadRetirement<'_> {
    pub fn closing_slot(&self) -> u32 {
        self.slot
    }

    /// A detached session can still own a running pane without a live slot.
    pub fn needs_workspace(&self, id: &[u16]) -> bool {
        id != self.closing
            && !self.live.cleanup.detail(id).is_some_and(|cleanup| {
                cleanup.phase != CleanupPhase::Superseded
                    && cleanup
                        .removal
                        .as_ref()
                        .is_some_and(super::removal::Removal::uploads_released)
            })
    }

    pub fn sibling_slots(&self) -> impl Iterator<Item = u32> + '_ {
        self.live
            .entries
            .iter()
            .filter_map(|(slot, id)| self.needs_workspace(id).then_some(*slot))
    }
}
