use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_core::subagent_sources::{SubagentSources, file_name};
use reverie_host::subagent_discovery;
use std::path::PathBuf;

#[napi]
#[derive(Default)]
pub struct OfficeSubagentSources(SubagentSources);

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
    pub fn register(
        &mut self,
        path: Utf16String,
        agent: Utf16String,
        session: Utf16String,
    ) -> Option<u32> {
        self.0
            .register(path.to_vec(), agent.to_vec(), session.to_vec())
    }

    #[napi]
    pub fn advance(&mut self, path: Utf16String, generation: u32, position: f64) -> bool {
        self.0.advance(&path, generation, position)
    }

    #[napi]
    pub fn remove(&mut self, path: Utf16String) {
        self.0.remove(&path);
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0.clear();
    }
}
