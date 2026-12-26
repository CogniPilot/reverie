//! Project only the remaining JavaScript-owned workspace paths. Membership,
//! the current cleanup turn and retained records come from the Rust owners.
use super::{OfficeLiveSessions, OfficeSessionCleanup, OfficeStateSessions};
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_host::session_artifacts::uploads::{RetiredUploads, UploadInspection};
use std::{collections::HashMap, path::PathBuf};

#[napi(object, object_to_js = false)]
pub struct OfficeWorkspacePath {
    pub slot: u32,
    pub working_dir: Utf16String,
    pub remote: bool,
}

fn observe(entries: Vec<OfficeWorkspacePath>, closing: u32) -> Option<HashMap<u32, PathBuf>> {
    let mut observed = HashMap::new();
    for entry in entries {
        let path = String::from_utf16(&entry.working_dir).ok()?;
        if (entry.slot == closing && entry.remote)
            || observed.insert(entry.slot, PathBuf::from(path)).is_some()
        {
            return None;
        }
    }
    Some(observed)
}

#[napi]
pub struct OfficeUploadInspection(Option<UploadInspection>);

pub struct InspectUploads {
    root: Utf16String,
    data_dir: Utf16String,
    live: Vec<Utf16String>,
    saved: Vec<String>,
}

impl Task for InspectUploads {
    type Output = Option<UploadInspection>;
    type JsValue = OfficeUploadInspection;

    fn compute(&mut self) -> Result<Self::Output> {
        let (Ok(root), Ok(data_dir)) = (
            String::from_utf16(&self.root),
            String::from_utf16(&self.data_dir),
        ) else {
            return Ok(None);
        };
        let workspaces = self
            .live
            .iter()
            .filter_map(|path| String::from_utf16(path).ok())
            .chain(std::mem::take(&mut self.saved))
            .map(PathBuf::from);
        Ok(UploadInspection::inspect(
            root.as_ref(),
            data_dir.as_ref(),
            workspaces,
        ))
    }

    fn resolve(&mut self, _env: Env, inspection: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficeUploadInspection(inspection))
    }
}

#[napi]
impl OfficeLiveSessions {
    /// All potentially slow sibling probes happen off the Office thread.
    /// The result can only narrow the directories eligible for removal.
    #[napi]
    pub fn inspect_uploads(
        &self,
        saved: &OfficeStateSessions,
        live: Vec<Utf16String>,
        root: Utf16String,
        data_dir: Utf16String,
    ) -> AsyncTask<InspectUploads> {
        AsyncTask::new(InspectUploads {
            root,
            data_dir,
            live,
            saved: saved
                .retained_upload_workspaces(|_| true)
                .unwrap_or_default(),
        })
    }

    /// Take the names during the admitted turn. Never move a live path into
    /// an async task that may run after a new registration uses that path.
    #[napi]
    pub fn retire_uploads(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        saved: &OfficeStateSessions,
        entries: Vec<OfficeWorkspacePath>,
        inspection: &mut OfficeUploadInspection,
    ) -> Result<AsyncTask<DiscardUploads>> {
        let scope = self
            .0
            .take_upload_retirement(&cleanup.claim)
            .ok_or_else(|| Error::from_reason("Session upload cleanup is no longer current"))?;
        let detach = || {
            let paths = observe(entries, scope.closing_slot())?;
            let retained = saved.retained_upload_workspaces(|id| scope.needs_workspace(id))?;
            Some(inspection.0.take()?.detach(&scope, &paths, &retained))
        };
        Ok(AsyncTask::new(DiscardUploads(detach().unwrap_or_default())))
    }
}

pub struct DiscardUploads(RetiredUploads);

impl Task for DiscardUploads {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> Result<()> {
        std::mem::take(&mut self.0).discard();
        Ok(())
    }

    fn resolve(&mut self, _env: Env, (): ()) -> Result<()> {
        Ok(())
    }
}
