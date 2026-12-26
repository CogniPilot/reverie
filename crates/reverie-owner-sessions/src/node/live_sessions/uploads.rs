//! Inspect the native workspace identities and recheck the registered users at handoff.
use super::{OfficeLiveSessions, OfficeSessionCleanup, OfficeStateSessions};
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_host::session_artifacts::uploads::{RetiredUploads, UploadInspection};
use std::path::PathBuf;

#[napi]
pub struct OfficeUploadInspection(Option<UploadInspection>);

pub struct InspectUploads {
    root: Utf16String,
    data_dir: Utf16String,
    paths: Vec<String>,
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
        let workspaces = std::mem::take(&mut self.paths)
            .into_iter()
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
        root: Utf16String,
        data_dir: Utf16String,
    ) -> AsyncTask<InspectUploads> {
        AsyncTask::new(InspectUploads {
            root,
            data_dir,
            paths: self
                .0
                .upload_workspaces()
                .chain(
                    saved
                        .retained_upload_workspaces(|_| true)
                        .unwrap_or_default(),
                )
                .collect(),
        })
    }

    /// Take the names during the admitted turn. Never move a live path into
    /// an async task that may run after a new registration uses that path.
    #[napi]
    pub fn retire_uploads(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        saved: &OfficeStateSessions,
        inspection: &mut OfficeUploadInspection,
    ) -> Result<AsyncTask<DiscardUploads>> {
        let scope = self
            .0
            .take_upload_retirement(&cleanup.claim)
            .ok_or_else(|| Error::from_reason("Session upload cleanup is no longer current"))?;
        let mut detach = || {
            let retained = saved.retained_upload_workspaces(|id| scope.needs_workspace(id))?;
            Some(inspection.0.take()?.detach(&scope, &retained))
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
