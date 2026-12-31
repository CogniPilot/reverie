//! Carry the stopped registration through the filesystem inspection. Only the
//! claim that started it can detach the observed files on the Office thread.
use super::{OfficeLiveSessions, OfficeSessionCleanup, OfficeStateSessions};
use crate::node::queue_owned;
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, PromiseRaw, Utf16String},
};
use napi_derive::napi;
use reverie_core::live_sessions::SessionFileSelection;
use reverie_host::session_artifacts::{FileInspection, FileLocations, RetiredFiles, preamble};
use std::{path::PathBuf, time::SystemTime};

#[napi(object, object_to_js = false)]
pub struct OfficeSessionFileLocations {
    pub data_dir: Utf16String,
    pub cache_dir: Utf16String,
    pub worker: bool,
}

fn text(value: &Utf16String) -> Result<String> {
    String::from_utf16(value).map_err(|_| Error::from_reason("Invalid session file path"))
}

impl OfficeSessionFileLocations {
    fn decode(&self) -> Result<FileLocations> {
        Ok(FileLocations {
            data: text(&self.data_dir)?.into(),
            cache: text(&self.cache_dir)?.into(),
            worker: self.worker,
        })
    }
}

#[napi]
pub fn office_session_model_directory(
    roots: OfficeSessionFileLocations,
    id: Utf16String,
) -> Result<String> {
    roots
        .decode()?
        .model_directory(&text(&id)?)?
        .into_os_string()
        .into_string()
        .map_err(|_| Error::from_reason("Invalid model directory"))
}

#[napi]
pub fn office_retire_session_model_directory(
    roots: OfficeSessionFileLocations,
    id: Utf16String,
    reported: Utf16String,
) -> Result<AsyncTask<DiscardSessionFiles>> {
    // Detach synchronously, before the next launch can reuse the public name.
    let files = roots
        .decode()?
        .retire_model(&text(&id)?, text(&reported)?.as_ref());
    Ok(AsyncTask::new(DiscardSessionFiles(files)))
}

#[napi]
pub async fn office_seed_agent_preamble(
    cache: Utf16String,
    id: Utf16String,
    source: Utf16String,
) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        preamble::seed(text(&cache)?.as_ref(), &text(&id)?, text(&source)?.as_ref())?;
        Ok(())
    })
    .await
    .map_err(|error| Error::from_reason(error.to_string()))?
}

#[napi]
pub async fn office_prune_agent_preambles(
    cache: Utf16String,
    keep: Vec<Utf16String>,
) -> Result<u32> {
    tokio::task::spawn_blocking(move || {
        let keep = keep.iter().map(text).collect::<Result<_>>()?;
        Ok(preamble::prune(
            text(&cache)?.as_ref(),
            &keep,
            SystemTime::now(),
        ))
    })
    .await
    .map_err(|error| Error::from_reason(error.to_string()))?
}

#[napi]
pub struct OfficeSessionFileInspection(Option<FileInspection>);

struct InspectSessionFiles {
    selection: Option<SessionFileSelection>,
    locations: FileLocations,
    paths: Vec<String>,
}

fn expired() -> Error {
    Error::from_reason("Session file cleanup is no longer current")
}

impl Task for InspectSessionFiles {
    type Output = FileInspection;
    type JsValue = OfficeSessionFileInspection;

    fn compute(&mut self) -> Result<Self::Output> {
        let workspaces = std::mem::take(&mut self.paths)
            .into_iter()
            .map(PathBuf::from);
        Ok(FileInspection::inspect(
            self.selection.take().ok_or_else(expired)?,
            &self.locations,
            workspaces,
        ))
    }

    fn resolve(&mut self, _env: Env, inspection: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficeSessionFileInspection(Some(inspection)))
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn inspect_session_files<'env>(
        &mut self,
        env: &'env Env,
        cleanup: &OfficeSessionCleanup,
        saved: &OfficeStateSessions,
        roots: OfficeSessionFileLocations,
        probed: Option<Utf16String>,
    ) -> Result<PromiseRaw<'env, OfficeSessionFileInspection>> {
        let locations = roots.decode()?;
        let probed = probed.as_ref().and_then(|value| text(value).ok());
        let selection = self
            .0
            .select_session_files(&cleanup.claim, probed.as_deref())
            .ok_or_else(expired)?;
        let paths = if selection.workspace().is_some() {
            self.0
                .upload_workspaces()
                .chain(
                    saved
                        .retained_upload_workspaces(|_| true)
                        .unwrap_or_default(),
                )
                .collect()
        } else {
            Vec::new()
        };
        queue_owned(
            env,
            InspectSessionFiles {
                selection: Some(selection),
                locations,
                paths,
            },
        )
    }

    #[napi]
    pub fn retire_session_files<'env>(
        &mut self,
        env: &'env Env,
        cleanup: &OfficeSessionCleanup,
        saved: &OfficeStateSessions,
        inspection: &mut OfficeSessionFileInspection,
    ) -> Result<PromiseRaw<'env, ()>> {
        let files = inspection
            .0
            .take()
            .and_then(|plan| {
                plan.retire(&mut self.0, &cleanup.claim, |scope| {
                    saved.retained_upload_workspaces(|id| scope.needs_workspace(id))
                })
            })
            .ok_or_else(expired)?;
        queue_owned(env, DiscardSessionFiles(files))
    }
}

pub struct DiscardSessionFiles(RetiredFiles);

impl Task for DiscardSessionFiles {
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
