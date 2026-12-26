//! Background transport for the Claude history view.
use napi::{
    Env, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::claude_history::{self, Row};
use std::path::PathBuf;

#[napi(object, object_from_js = false)]
pub struct OfficeClaudeHistoryRow {
    pub session_id: String,
    pub project_key: String,
    pub working_dir: Utf16String,
    pub working_dir_exact: bool,
    pub size_bytes: f64,
    pub modified_ms: f64,
    pub first_prompt: Option<Utf16String>,
    pub last_prompt: Option<Utf16String>,
    pub git_branch: Option<Utf16String>,
    pub worktree_name: Option<Utf16String>,
    pub worktree_repo: Option<Utf16String>,
}

impl From<Row> for OfficeClaudeHistoryRow {
    fn from(row: Row) -> Self {
        Self {
            session_id: row.session_id,
            project_key: row.project_key,
            working_dir: row.working_dir.into(),
            working_dir_exact: row.working_dir_exact,
            size_bytes: row.size_bytes as f64,
            modified_ms: row.modified_ms,
            first_prompt: row.first_prompt.map(Into::into),
            last_prompt: row.last_prompt.map(Into::into),
            git_branch: row.git_branch.map(Into::into),
            worktree_name: row.worktree_name.map(Into::into),
            worktree_repo: row.worktree_repo.map(Into::into),
        }
    }
}

#[napi]
pub fn office_claude_history(
    projects: String,
    home: String,
    key: Option<String>,
) -> AsyncTask<ReadHistory> {
    AsyncTask::new(ReadHistory {
        projects: projects.into(),
        home,
        key,
    })
}

pub struct ReadHistory {
    projects: PathBuf,
    home: String,
    key: Option<String>,
}

impl Task for ReadHistory {
    type Output = Vec<Row>;
    type JsValue = Vec<OfficeClaudeHistoryRow>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(claude_history::scan(
            &self.projects,
            &self.home,
            self.key.as_deref(),
        ))
    }

    fn resolve(&mut self, _env: Env, rows: Self::Output) -> Result<Self::JsValue> {
        Ok(rows.into_iter().map(Into::into).collect())
    }
}
