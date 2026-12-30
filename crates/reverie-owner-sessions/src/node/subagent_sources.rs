use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, PromiseRaw, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::subagent_monitor::Monitor;
use reverie_core::subagent_sources::{SubagentSources, description, file_name};
use reverie_host::{
    subagent_discovery,
    transcript_file::{self, DiscoveryView, FileObservation, TranscriptFile},
};
use std::path::PathBuf;

mod deadlines;
mod directory;
mod monitor;
mod roster;
mod stop;
mod transcript;
pub use directory::{OfficeSubagentDirectoryChange, OfficeSubagentDirectoryWatch};
pub use monitor::{
    OfficeAgentFileCheck, OfficeAgentProcessCheck, OfficeSubagentPass, OfficeSubagentRun,
};
pub use roster::{
    OfficeAgentRegistration, OfficeAgentRow, OfficeAgentStatus, OfficeRegisteredAgent,
};
pub use stop::{OfficeAgentCensus, OfficeAgentExits, ScanStop, WaitForExits};
pub use transcript::{
    OfficeSubagentBatch, OfficeSubagentEvent, OfficeSubagentPublication, OfficeSubagentReadClaim,
    ReadTranscript, office_read_subagent_transcript,
};

#[napi]
#[derive(Default)]
pub struct OfficeSubagentSources(SubagentSources, Monitor, deadlines::Pending);

impl OfficeSubagentSources {
    pub(super) fn roster(&self) -> &SubagentSources {
        &self.0
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentFile {
    pub id: Utf16String,
    pub metadata: bool,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentSource {
    pub agent: Utf16String,
    pub session: Utf16String,
    pub generation: u32,
    pub position: f64,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentDirectory {
    pub path: String,
    pub project: String,
    pub session: String,
}

#[napi]
pub fn office_read_subagent_history(
    path: String,
    limit: Option<f64>,
) -> Result<AsyncTask<ReadHistory>> {
    let limit = limit
        .filter(|value| value.is_finite())
        .map(|value| value as usize);
    Ok(AsyncTask::new(ReadHistory(transcript_path(path)?, limit)))
}

pub struct ReadHistory(PathBuf, Option<usize>);

impl Task for ReadHistory {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<Self::Output> {
        TranscriptFile::open(&self.0)
            .and_then(|mut transcript| transcript.history(self.1))
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, json: Self::Output) -> Result<Self::JsValue> {
        Ok(json)
    }
}

#[napi]
pub fn office_subagent_prompt_title(text: Utf16String) -> Utf16String {
    description::prompt_title(&text).into()
}

fn transcript_path(path: String) -> Result<PathBuf> {
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(Error::from_reason("Invalid subagent transcript path"));
    }
    Ok(path)
}

#[napi(string_enum = "lowercase")]
pub enum OfficeSubagentFileView {
    Facts,
    Opening,
    Sidecar,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentFileObservation {
    pub size: f64,
    pub modified_at: f64,
    pub born_at: f64,
    pub text: Option<Utf16String>,
}

#[napi]
pub fn office_inspect_subagent_file(
    path: String,
    view: OfficeSubagentFileView,
) -> Result<AsyncTask<InspectFile>> {
    let view = match view {
        OfficeSubagentFileView::Facts => DiscoveryView::Facts,
        OfficeSubagentFileView::Opening => DiscoveryView::Opening,
        OfficeSubagentFileView::Sidecar => DiscoveryView::Sidecar,
    };
    Ok(AsyncTask::new(InspectFile(transcript_path(path)?, view)))
}

pub struct InspectFile(PathBuf, DiscoveryView);

impl Task for InspectFile {
    type Output = FileObservation;
    type JsValue = OfficeSubagentFileObservation;

    fn compute(&mut self) -> Result<Self::Output> {
        transcript_file::inspect(&self.0, &self.1)
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, file: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficeSubagentFileObservation {
            size: file.size as f64,
            modified_at: file.modified_at,
            born_at: file.born_at,
            text: file.text.map(Into::into),
        })
    }
}

#[napi]
pub fn office_list_subagent_files(path: String) -> Result<AsyncTask<ListFiles>> {
    Ok(AsyncTask::new(ListFiles(transcript_path(path)?)))
}

pub struct ListFiles(PathBuf);

impl Task for ListFiles {
    type Output = Vec<String>;
    type JsValue = Vec<String>;

    fn compute(&mut self) -> Result<Self::Output> {
        subagent_discovery::transcript_names(&self.0)
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, names: Self::Output) -> Result<Self::JsValue> {
        Ok(names)
    }
}

#[napi]
pub fn office_discover_subagent_directories(root: String) -> AsyncTask<DiscoverDirectories> {
    AsyncTask::new(DiscoverDirectories(root.into()))
}

pub struct DiscoverDirectories(PathBuf);

impl Task for DiscoverDirectories {
    type Output = Vec<subagent_discovery::Directory>;
    type JsValue = Vec<OfficeSubagentDirectory>;

    fn compute(&mut self) -> Result<Self::Output> {
        subagent_discovery::directories(&self.0)
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, directories: Self::Output) -> Result<Self::JsValue> {
        Ok(directories
            .into_iter()
            .filter_map(|directory| {
                Some(OfficeSubagentDirectory {
                    path: directory.path.into_os_string().into_string().ok()?,
                    project: directory.project,
                    session: directory.session,
                })
            })
            .collect())
    }
}

#[napi]
pub fn office_subagent_file(name: Utf16String) -> Option<OfficeSubagentFile> {
    file_name(&name).map(|file| OfficeSubagentFile {
        id: file.id.into(),
        metadata: file.metadata,
    })
}

#[napi]
impl OfficeSubagentSources {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn parent_description<'env>(
        &mut self,
        env: &'env Env,
        path: String,
        agent: Utf16String,
    ) -> Result<Option<PromiseRaw<'env, Option<Utf16String>>>> {
        let Some(read) = self.1.parent_read(transcript_path(path)?) else {
            return Ok(None);
        };
        env.spawn_future(async move { Ok(read.description(&agent).await.map(Into::into)) })
            .map(Some)
    }

    #[napi(getter)]
    pub fn watched(&self) -> u32 {
        self.1.watched().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn admit_discovery(&self, initial: bool, modified: f64, now: f64) -> bool {
        self.1.admit_discovery(initial, modified, now)
    }

    #[napi(getter)]
    pub fn positions(&self) -> u32 {
        self.0.registered_positions().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn source(&self, path: Utf16String) -> Option<OfficeSubagentSource> {
        self.0.source(&path).map(|source| OfficeSubagentSource {
            agent: source.agent.clone().into(),
            session: source.session.clone().into(),
            generation: source.generation,
            position: source.position(),
        })
    }

    #[napi]
    pub fn current(&self, path: Utf16String, generation: u32) -> bool {
        self.0
            .source(&path)
            .is_some_and(|source| source.generation == generation)
    }

    #[napi(getter)]
    pub fn pending_tool_calls(&self) -> u32 {
        self.0.pending_tool_calls().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn clear(&mut self) {
        self.1.stop();
        self.2.clear();
        self.0.clear();
    }
}
