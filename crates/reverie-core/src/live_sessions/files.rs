//! Select the files of one stopped registration, then bind the completed
//! inspection to the same removal turn before handing off any public name.
use super::{CleanupPhase, LiveSessions, SessionCleanup};
use std::sync::Arc;

pub(super) enum FileStep {
    Pending,
    Inspecting(Arc<()>),
    Retired { uploads_released: bool },
}

/// An opaque, single-use selection. An ID alone cannot authorize retiring files.
pub struct SessionFileSelection {
    ticket: Arc<()>,
    session_id: Option<String>,
    workspace: Option<String>,
}

impl SessionFileSelection {
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn workspace(&self) -> Option<&str> {
        self.workspace.as_deref()
    }
}

pub struct FileRetirement<'a> {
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

    fn file_step(&mut self, claim: &SessionCleanup) -> Option<&mut FileStep> {
        if self.cleanup_phase(claim)? != &CleanupPhase::Pending {
            return None;
        }
        self.get(&claim.id)?;
        let cleanup = self.cleanup.detail_mut(&claim.id)?;
        cleanup.killing.then_some(())?;
        cleanup.removal.as_mut()?.file_step()
    }

    pub fn select_session_files(
        &mut self,
        claim: &SessionCleanup,
        probed: Option<&str>,
    ) -> Option<SessionFileSelection> {
        let origin = self.indices.get(&claim.id)?.session.origin();
        let workspace = local_workspace(origin).filter(|root| Some(root.as_str()) == probed);
        let step = self.file_step(claim)?;
        if !matches!(step, FileStep::Pending) {
            return None;
        }
        let ticket = Arc::new(());
        *step = FileStep::Inspecting(Arc::clone(&ticket));
        Some(SessionFileSelection {
            ticket,
            session_id: String::from_utf16(&claim.id).ok(),
            workspace,
        })
    }

    pub fn take_file_retirement<'a>(
        &'a mut self,
        claim: &'a SessionCleanup,
        selection: &SessionFileSelection,
    ) -> Option<FileRetirement<'a>> {
        let step = self.file_step(claim)?;
        if !matches!(step, FileStep::Inspecting(ticket) if Arc::ptr_eq(ticket, &selection.ticket)) {
            return None;
        }
        *step = FileStep::Retired {
            uploads_released: selection.workspace.is_some(),
        };
        Some(FileRetirement {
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

impl FileRetirement<'_> {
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
