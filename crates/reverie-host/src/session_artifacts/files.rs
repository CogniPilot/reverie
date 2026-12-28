//! The same session and Office select cache files, isolated model configuration
//! and workspace uploads. Only a successful stop enters this removal phase.
use super::{
    preamble,
    retirement::{RetiredFiles, Selected},
    uploads::UploadInspection,
};
use reverie_core::live_sessions::{
    FileRetirement, LiveSessions, SessionCleanup, SessionFileSelection,
};
use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

pub struct FileLocations {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub worker: bool,
}

pub(super) fn component(id: &str) -> io::Result<&str> {
    if matches!(id, "" | "." | "..") || id.contains(['/', '\\', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid session file name",
        ));
    }
    Ok(id)
}

impl FileLocations {
    /// Workers mount model configuration only below the account directory.
    fn model_root(&self) -> &'static Path {
        Path::new(if self.worker {
            "accounts/.custom-models"
        } else {
            "custom-model-configs"
        })
    }

    pub fn model_directory(&self, id: &str) -> io::Result<PathBuf> {
        Ok(self.data.join(self.model_root()).join(component(id)?))
    }

    fn inspect_model(&self, id: &str) -> Option<Selected> {
        // Resolve the configured root itself, but never a planted link in it.
        let mut path = self.data.canonicalize().ok()?;
        for part in self.model_root() {
            path.push(part);
            if !path.symlink_metadata().ok()?.is_dir() {
                return None;
            }
        }
        Selected::directory(path.join(component(id).ok()?))
    }

    /// A provider switch can retire its old configuration without stopping
    /// the session. Saved bookkeeping can veto the computed path, never pick it.
    pub fn retire_model(&self, id: &str, reported: &Path) -> RetiredFiles {
        let mut files = RetiredFiles::default();
        if self.model_directory(id).as_deref().ok() == Some(reported) {
            files
                .0
                .extend(self.inspect_model(id).and_then(Selected::detach));
        }
        files
    }
}

pub struct FileInspection {
    selection: SessionFileSelection,
    preamble: Option<Selected>,
    model: Option<Selected>,
    uploads: Option<UploadInspection>,
}

impl FileInspection {
    pub fn inspect(
        selection: SessionFileSelection,
        locations: &FileLocations,
        workspaces: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        let id = selection.session_id();
        let preamble = id
            .and_then(|id| preamble::path(&locations.cache, id).ok())
            .and_then(Selected::file);
        let model = id.and_then(|id| locations.inspect_model(id));
        let uploads = selection.workspace().and_then(|workspace| {
            UploadInspection::inspect(Path::new(workspace), &locations.data, workspaces)
        });
        Self {
            selection,
            preamble,
            model,
            uploads,
        }
    }

    /// No await or callback into the console between checking the original
    /// registration and detaching its files. Only shared uploads need siblings.
    pub fn retire(
        self,
        live: &mut LiveSessions,
        cleanup: &SessionCleanup,
        retained: impl FnOnce(&FileRetirement<'_>) -> Option<Vec<String>>,
    ) -> Option<RetiredFiles> {
        let scope = live.take_file_retirement(cleanup, &self.selection)?;
        let mut files = self
            .uploads
            .and_then(|uploads| Some(uploads.detach(&scope, &retained(&scope)?)))
            .unwrap_or_default();
        files.0.extend(self.preamble.and_then(Selected::detach));
        files.0.extend(self.model.and_then(Selected::detach));
        Some(files)
    }
}
