use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::subagent_monitor::Monitor;
use reverie_core::subagent_sources::{SubagentSources, file_name};
use reverie_host::{
    subagent_discovery,
    transcript_file::{
        self, DiscoveryView, FileObservation, ParentDescription, Records, TranscriptFile,
    },
};
use std::path::PathBuf;

mod deadlines;
mod monitor;
mod roster;
mod stop;
pub use monitor::{
    OfficeAgentFileCheck, OfficeAgentProcessCheck, OfficeSubagentPass, OfficeSubagentRun,
};
pub use roster::{
    OfficeAgentRegistration, OfficeAgentRow, OfficeAgentStatus, OfficeRegisteredAgent,
};
pub use stop::OfficeAgentStop;

#[napi]
#[derive(Default)]
pub struct OfficeSubagentSources(SubagentSources, Monitor, deadlines::Pending);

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

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentReadClaim {
    pub ticket: u32,
    pub position: f64,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentBatch {
    pub lines: Vec<String>,
    pub position: f64,
    pub more: bool,
}

const MAX_SAFE_POSITION: f64 = 9_007_199_254_740_991.0;

#[napi]
pub fn office_read_subagent_transcript(
    path: String,
    position: f64,
) -> Result<AsyncTask<ReadTranscript>> {
    let path = PathBuf::from(path);
    if !path.is_absolute()
        || !(0.0..=MAX_SAFE_POSITION).contains(&position)
        || position.fract() != 0.0
    {
        return Err(Error::from_reason("Invalid subagent transcript read"));
    }
    Ok(AsyncTask::new(ReadTranscript(path, position as u64)))
}

pub struct ReadTranscript(PathBuf, u64);

impl Task for ReadTranscript {
    type Output = Records;
    type JsValue = OfficeSubagentBatch;

    fn compute(&mut self) -> Result<Self::Output> {
        TranscriptFile::open(&self.0)
            .and_then(|mut transcript| transcript.records_at(self.1))
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, records: Records) -> Result<Self::JsValue> {
        let position = records.position as f64;
        if position > MAX_SAFE_POSITION {
            return Err(Error::from_reason(
                "Subagent transcript position is too large",
            ));
        }
        Ok(OfficeSubagentBatch {
            lines: records.lines,
            position,
            more: records.more,
        })
    }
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

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentParentDescription {
    pub agent: Utf16String,
    pub description: Utf16String,
}

#[napi]
pub fn office_read_subagent_parent_descriptions(
    path: String,
) -> Result<AsyncTask<ReadParentDescriptions>> {
    Ok(AsyncTask::new(ReadParentDescriptions(transcript_path(
        path,
    )?)))
}

pub struct ReadParentDescriptions(PathBuf);

impl Task for ReadParentDescriptions {
    type Output = Vec<ParentDescription>;
    type JsValue = Vec<OfficeSubagentParentDescription>;

    fn compute(&mut self) -> Result<Self::Output> {
        TranscriptFile::open(&self.0)
            .and_then(|mut transcript| transcript.parent_descriptions())
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, descriptions: Self::Output) -> Result<Self::JsValue> {
        Ok(descriptions
            .into_iter()
            .map(|entry| OfficeSubagentParentDescription {
                agent: entry.agent.into(),
                description: entry.description.into(),
            })
            .collect())
    }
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
    pub fn watch(&mut self, directory: Utf16String) -> bool {
        self.0.watch(directory.to_vec())
    }

    #[napi]
    pub fn unwatch(&mut self, directory: Utf16String) {
        self.0.unwatch(&directory);
    }

    #[napi(getter)]
    pub fn watched(&self) -> u32 {
        self.0.watched().try_into().unwrap_or(u32::MAX)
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

    #[napi]
    pub fn begin_read(
        &mut self,
        path: Utf16String,
        generation: u32,
    ) -> Option<OfficeSubagentReadClaim> {
        self.0
            .begin_read(&path, generation)
            .map(|claim| OfficeSubagentReadClaim {
                ticket: claim.ticket,
                position: claim.position,
            })
    }

    #[napi]
    pub fn finish_read(
        &mut self,
        path: Utf16String,
        generation: u32,
        ticket: u32,
        position: Option<f64>,
    ) -> Option<bool> {
        self.0.finish_read(&path, generation, ticket, position)
    }

    #[napi]
    pub fn record_tool_call(
        &mut self,
        path: Utf16String,
        generation: u32,
        id: Utf16String,
        name: Utf16String,
        observed_at: f64,
    ) {
        self.0
            .record_tool_call(&path, generation, id.to_vec(), name.to_vec(), observed_at);
    }

    #[napi]
    pub fn take_tool_call(
        &mut self,
        path: Utf16String,
        generation: u32,
        id: Utf16String,
    ) -> Option<Utf16String> {
        self.0
            .take_tool_call(&path, generation, &id)
            .map(Into::into)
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
