//! Node transport for Claude transcript choices and the bounded pin cache.
use indexmap::IndexMap;
use napi::{
    Env, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::claude_selection::{
    self, LegacyRelaunch, Selection, SubmitObservation,
};
use std::path::PathBuf;

const PIN_CACHE_LIMIT: usize = 1024;

#[napi]
#[derive(Default)]
pub struct OfficeClaudePins(IndexMap<Vec<u16>, (f64, String)>);

#[napi]
impl OfficeClaudePins {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn known(&mut self, session: Utf16String, submitted: f64) -> Option<String> {
        let key = session.to_vec();
        let entry = self.0.shift_remove(&key)?;
        let result = (entry.0 == submitted).then(|| entry.1.clone());
        self.0.insert(key, entry);
        result
    }

    #[napi]
    pub fn remember(&mut self, session: Utf16String, submitted: f64, conversation: String) {
        let key = session.to_vec();
        self.0.shift_remove(&key);
        self.0.insert(key, (submitted, conversation));
        if self.0.len() > PIN_CACHE_LIMIT {
            self.0.shift_remove_index(0);
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeClaudeTranscript {
    pub session_id: String,
    pub path: String,
}

#[napi]
pub fn office_find_claude_transcript(
    projects: String,
    conversation: String,
    session: String,
) -> AsyncTask<FindTranscript> {
    AsyncTask::new(FindTranscript(
        PathBuf::from(projects),
        conversation,
        session,
    ))
}

pub struct FindTranscript(PathBuf, String, String);

impl Task for FindTranscript {
    type Output = Option<Selection>;
    type JsValue = Option<OfficeClaudeTranscript>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(claude_selection::find(&self.0, &self.1, &self.2))
    }

    fn resolve(&mut self, _env: Env, selection: Self::Output) -> Result<Self::JsValue> {
        Ok(selection.and_then(|selection| {
            Some(OfficeClaudeTranscript {
                session_id: selection.session_id,
                path: selection.path.into_os_string().into_string().ok()?,
            })
        }))
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeLegacyClaudeResume {
    pub pinned: Option<Utf16String>,
    pub rejected: Vec<Utf16String>,
}

#[napi]
pub fn office_select_legacy_claude_resume(
    projects: String,
    candidates: Vec<Utf16String>,
    pattern: Option<String>,
) -> AsyncTask<SelectLegacyResume> {
    AsyncTask::new(SelectLegacyResume {
        projects: projects.into(),
        candidates: candidates.into_iter().map(|id| id.to_vec()).collect(),
        pattern,
    })
}

pub struct SelectLegacyResume {
    projects: PathBuf,
    candidates: Vec<Vec<u16>>,
    pattern: Option<String>,
}

impl Task for SelectLegacyResume {
    type Output = LegacyRelaunch;
    type JsValue = OfficeLegacyClaudeResume;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(claude_selection::legacy_relaunch(
            &self.projects,
            std::mem::take(&mut self.candidates),
            self.pattern.as_deref(),
        ))
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficeLegacyClaudeResume {
            pinned: result.pinned.map(Into::into),
            rejected: result.rejected.into_iter().map(Into::into).collect(),
        })
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeClaudeSubmit {
    pub current: String,
    pub working_dir: Utf16String,
    pub timestamp: f64,
    pub sibling_conversations: Vec<String>,
    pub sibling_timestamps: Vec<f64>,
}

#[napi]
pub fn office_correlate_claude_transcript(
    history: String,
    projects: String,
    observation: OfficeClaudeSubmit,
) -> AsyncTask<CorrelateTranscript> {
    AsyncTask::new(CorrelateTranscript {
        history: history.into(),
        projects: projects.into(),
        current: observation.current,
        observation: SubmitObservation {
            working_dir: observation.working_dir.to_vec(),
            timestamp: observation.timestamp,
            sibling_conversations: observation.sibling_conversations,
            sibling_timestamps: observation.sibling_timestamps,
        },
    })
}

pub struct CorrelateTranscript {
    history: PathBuf,
    projects: PathBuf,
    current: String,
    observation: SubmitObservation,
}

impl Task for CorrelateTranscript {
    type Output = Option<String>;
    type JsValue = Option<String>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(claude_selection::correlate(
            &self.history,
            &self.projects,
            &self.current,
            &self.observation,
        ))
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        Ok(result)
    }
}
