//! Send native Bash tool observations to the console's event listeners.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::bash_observer::{Observer, Tool};

#[napi]
pub struct OfficeBashObserver(Observer);

#[napi(object, object_from_js = false)]
pub struct OfficeBashTool {
    pub id: String,
    pub command: Utf16String,
    pub file_paths: Vec<Utf16String>,
    pub timeout: Option<Utf16String>,
    pub started_at: f64,
    pub status: String,
}

impl From<Tool> for OfficeBashTool {
    fn from(tool: Tool) -> Self {
        Self {
            id: tool.id,
            command: tool.command.into(),
            file_paths: tool.paths.into_iter().map(Into::into).collect(),
            timeout: tool.timeout.map(Into::into),
            started_at: tool.started,
            status: if tool.complete {
                "completed"
            } else {
                "running"
            }
            .into(),
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeBashChange {
    pub tool: OfficeBashTool,
    pub expires_in_ms: Option<u32>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeTrackedPath {
    pub raw: Utf16String,
    pub normalized: Utf16String,
}

#[napi]
impl OfficeBashObserver {
    #[napi(constructor)]
    pub fn new(working: Utf16String, home: Utf16String) -> Self {
        Self(Observer::new(working.to_vec(), home.to_vec()))
    }

    #[napi]
    pub fn feed(&mut self, chunk: Utf16String, clean: bool, now: f64) -> Vec<OfficeBashChange> {
        self.0
            .feed(&chunk, clean, now, || crate::random_identifier().ok())
            .into_iter()
            .map(|change| OfficeBashChange {
                tool: change.tool.into(),
                expires_in_ms: change.expires_in_ms,
            })
            .collect()
    }

    #[napi(getter)]
    pub fn working_dir(&self) -> Utf16String {
        self.0.paths.working.clone().into()
    }

    #[napi(setter)]
    pub fn set_working_dir(&mut self, working: Utf16String) {
        self.0.paths.working = working.to_vec();
    }

    #[napi]
    pub fn normalize(&self, path: Utf16String) -> Utf16String {
        self.0.paths.normalize(&path).into()
    }

    #[napi]
    pub fn inside(&self, path: Utf16String) -> bool {
        self.0.paths.inside(&path)
    }

    #[napi]
    pub fn equivalent(&self, left: Utf16String, right: Utf16String) -> bool {
        self.0.paths.equivalent(&left, &right)
    }

    #[napi]
    pub fn deduplicate(&self, hints: Vec<Utf16String>) -> Vec<Utf16String> {
        self.0
            .paths
            .deduplicate(hints.into_iter().map(|path| path.to_vec()).collect())
            .into_iter()
            .map(Into::into)
            .collect()
    }

    #[napi]
    pub fn tracks(&self, path: Utf16String) -> bool {
        self.0.tracks(&path)
    }

    #[napi]
    pub fn tracked(&self) -> Vec<OfficeTrackedPath> {
        self.0
            .tracked()
            .map(|hint| OfficeTrackedPath {
                raw: hint.to_vec().into(),
                normalized: self.0.paths.normalize(hint).into(),
            })
            .collect()
    }

    #[napi]
    pub fn tools(&self) -> Vec<OfficeBashTool> {
        self.0.tools().cloned().map(Into::into).collect()
    }

    #[napi]
    pub fn remove(&mut self, id: String) {
        self.0.remove(&id);
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0.clear();
    }
}
