use crate::node::OfficePaneDeadline;
use napi_derive::napi;
use reverie_host::session_artifacts::{Artifact, DEBOUNCE_MS, SessionArtifacts, uploads};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};
use tokio::sync::watch;

struct Pending {
    generation: u32,
    ready_at: Instant,
    _cancel: watch::Sender<()>,
}

#[napi]
pub struct OfficeSessionArtifacts {
    session_id: String,
    scope: Option<SessionArtifacts>,
    pending: HashMap<String, Pending>,
    generation: u32,
}

#[napi(object, object_from_js = false)]
pub struct OfficeArtifact {
    pub session_id: String,
    pub file_path: String,
    pub relative_path: String,
    pub file_name: String,
    pub timestamp: f64,
    pub size: f64,
    pub extension: Option<String>,
    pub attachment_type: Option<String>,
}

#[napi]
impl OfficeSessionArtifacts {
    #[napi]
    pub fn upload_directory_names() -> Vec<String> {
        uploads::NAMES.into_iter().map(str::to_owned).collect()
    }

    #[napi]
    pub async fn upload_directories(root: String, data_dir: String) -> napi::Result<Vec<String>> {
        tokio::task::spawn_blocking(move || {
            uploads::directories(Path::new(&root), Path::new(&data_dir))
                .into_iter()
                .filter_map(|path| path.into_os_string().into_string().ok())
                .collect()
        })
        .await
        .map_err(|error| napi::Error::from_reason(error.to_string()))
    }

    #[napi(constructor)]
    pub fn new(session_id: String, working_dir: String) -> napi::Result<Self> {
        let scope = SessionArtifacts::new(Path::new(&working_dir), Self::upload_directory_names())
            .map_err(napi::Error::from)?;
        Ok(Self {
            session_id,
            scope: Some(scope),
            pending: HashMap::new(),
            generation: 0,
        })
    }

    #[napi]
    pub fn ignores(&self, path: String) -> bool {
        self.scope
            .as_ref()
            .is_none_or(|scope| scope.ignores(Path::new(&path)))
    }

    #[napi]
    pub fn schedule(&mut self, path: String) -> Option<OfficePaneDeadline> {
        let now = Instant::now();
        if !self.scope.as_mut()?.accepts(Path::new(&path), now) {
            return None;
        }
        self.generation = self.generation.checked_add(1)?;
        let (cancel, deadline) = OfficePaneDeadline::start(self.generation, DEBOUNCE_MS);
        self.pending.insert(
            path,
            Pending {
                generation: self.generation,
                ready_at: now + Duration::from_millis(DEBOUNCE_MS),
                _cancel: cancel,
            },
        );
        Some(deadline)
    }

    #[napi]
    pub fn finish(
        &mut self,
        path: String,
        generation: u32,
        timestamp: f64,
    ) -> napi::Result<Option<OfficeArtifact>> {
        let now = Instant::now();
        if self
            .pending
            .get(&path)
            .is_none_or(|entry| entry.generation != generation || entry.ready_at > now)
        {
            return Ok(None);
        }
        self.pending.remove(&path);
        let Some(scope) = self.scope.as_mut() else {
            return Ok(None);
        };
        let artifact = scope
            .discover(Path::new(&path), now)
            .map_err(napi::Error::from)?;
        Ok(artifact.map(|artifact| project(&self.session_id, path, timestamp, artifact)))
    }

    #[napi]
    pub fn close(&mut self) {
        self.pending.clear();
        self.scope = None;
    }
}

fn project(
    session_id: &str,
    file_path: String,
    timestamp: f64,
    artifact: Artifact,
) -> OfficeArtifact {
    let file_name = artifact
        .relative
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (extension, attachment_type) = artifact.attachment.map_or((None, None), |attachment| {
        (
            Some(attachment.extension),
            Some(attachment.viewer.to_owned()),
        )
    });
    OfficeArtifact {
        session_id: session_id.into(),
        file_path,
        relative_path: artifact.relative.to_string_lossy().into_owned(),
        file_name,
        timestamp,
        size: artifact.size as f64,
        extension,
        attachment_type,
    }
}
