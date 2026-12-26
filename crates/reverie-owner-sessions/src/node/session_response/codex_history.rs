//! Node transport for native Codex history and reboot aliases.
use napi::{
    Env, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::codex_selection::history::{
    CodexHistory, Row, ThreadAlias, ThreadInput, aliases,
};
use std::{path::PathBuf, sync::Arc};

#[napi]
#[derive(Default)]
pub struct OfficeCodexHistory(Arc<CodexHistory>);

#[napi]
impl OfficeCodexHistory {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn scan(&self, root: String, previews: bool) -> AsyncTask<ScanHistory> {
        AsyncTask::new(ScanHistory {
            history: self.0.clone(),
            root: root.into(),
            previews,
        })
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeCodexHistoryRow {
    pub session_id: Utf16String,
    pub originator: Option<Utf16String>,
    pub working_dir: Utf16String,
    pub size_bytes: f64,
    pub modified_ms: f64,
    pub first_prompt: Option<Utf16String>,
    pub last_prompt: Option<Utf16String>,
}

impl From<Row> for OfficeCodexHistoryRow {
    fn from(row: Row) -> Self {
        Self {
            session_id: row.thread.into(),
            originator: row.originator.map(Into::into),
            working_dir: row.cwd.into(),
            size_bytes: row.size as f64,
            modified_ms: row.modified_ms,
            first_prompt: row.first_prompt.map(Into::into),
            last_prompt: row.last_prompt.map(Into::into),
        }
    }
}

pub struct ScanHistory {
    history: Arc<CodexHistory>,
    root: PathBuf,
    previews: bool,
}

impl Task for ScanHistory {
    type Output = Vec<Row>;
    type JsValue = Vec<OfficeCodexHistoryRow>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(self.history.scan(&self.root, self.previews))
    }

    fn resolve(&mut self, _env: Env, rows: Self::Output) -> Result<Self::JsValue> {
        Ok(rows.into_iter().map(Into::into).collect())
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeCodexAliasInput {
    pub session_id: Utf16String,
    pub originator: Option<Utf16String>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeCodexThreadAlias {
    pub session: Utf16String,
    pub thread: Utf16String,
}

impl From<ThreadAlias> for OfficeCodexThreadAlias {
    fn from(alias: ThreadAlias) -> Self {
        Self {
            session: alias.session.into(),
            thread: alias.thread.into(),
        }
    }
}

#[napi]
pub fn office_codex_thread_aliases(
    rows: Vec<OfficeCodexAliasInput>,
) -> Vec<OfficeCodexThreadAlias> {
    aliases(
        rows.into_iter()
            .map(|row| ThreadInput {
                thread: row.session_id.to_vec(),
                originator: row.originator.map(|value| value.to_vec()),
            })
            .collect(),
    )
    .into_iter()
    .map(Into::into)
    .collect()
}
