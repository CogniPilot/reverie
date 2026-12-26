//! Borrow the current membership for the stopped session's upload handoff.
//! No other registration can be admitted until this borrow ends.
use super::{CleanupPhase, LiveSessions, SessionCleanup};

pub struct UploadRetirement<'a> {
    live: &'a LiveSessions,
    closing: &'a [u16],
}

impl LiveSessions {
    /// Enumerate only local workspaces for filesystem inspection. An absent
    /// or unrepresentable local path is still checked at retirement.
    pub fn upload_workspaces(&self) -> impl Iterator<Item = String> + '_ {
        self.indices
            .values()
            .filter_map(|row| local_workspace(row.session.origin()))
    }

    /// Only the file-removal turn may hand off workspace files, once. Merely
    /// starting a kill must not disqualify a sibling whose stop may still fail.
    pub fn take_upload_retirement<'a>(
        &'a mut self,
        claim: &'a SessionCleanup,
    ) -> Option<UploadRetirement<'a>> {
        if self.cleanup_phase(claim)? != &CleanupPhase::Pending {
            return None;
        }
        self.get(&claim.id)?;
        let cleanup = self.cleanup.detail_mut(&claim.id)?;
        if !cleanup.killing || !cleanup.removal.as_mut()?.release_uploads() {
            return None;
        }
        Some(UploadRetirement {
            live: self,
            closing: &claim.id,
        })
    }
}

fn local_workspace(origin: &super::SessionOrigin) -> Option<String> {
    if origin.remote {
        return None;
    }
    String::from_utf16(origin.working_dir.as_deref()?)
        .ok()
        .filter(|path| !path.is_empty())
}

impl UploadRetirement<'_> {
    /// A detached session can still own a running pane without a live slot.
    pub fn needs_workspace(&self, id: &[u16]) -> bool {
        id != self.closing
            && !self.live.cleanup.detail(id).is_some_and(|cleanup| {
                cleanup.current()
                    && cleanup
                        .removal
                        .as_ref()
                        .is_some_and(super::removal::Removal::uploads_released)
            })
    }

    pub fn closing_workspace(&self) -> Option<String> {
        local_workspace(self.live.indices.get(self.closing)?.session.origin())
    }

    pub fn sibling_workspaces(&self) -> impl Iterator<Item = Option<String>> + '_ {
        self.live.indices.iter().filter_map(|(id, row)| {
            let origin = row.session.origin();
            (!origin.remote && self.needs_workspace(id)).then(|| local_workspace(origin))
        })
    }
}
