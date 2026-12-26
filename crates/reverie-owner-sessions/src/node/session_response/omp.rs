//! Native OMP lookup and history transport for the paired console.
use napi::{
    Env, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::omp::{self, History};

#[napi]
pub fn office_mangle_omp_directory(home: Utf16String, cwd: Utf16String) -> Utf16String {
    omp::mangle(&home, &cwd).into()
}

#[napi]
pub fn office_latest_omp_session(home: Utf16String, cwd: Utf16String) -> Option<String> {
    omp::latest(&home, &cwd)
}

#[napi]
pub fn office_claim_omp_session(home: Utf16String, cwd: Utf16String) -> Option<Utf16String> {
    omp::claim(&home, &cwd).map(Into::into)
}

#[napi(object, object_from_js = false)]
pub struct OfficeOmpHistory {
    pub session_id: Utf16String,
    pub working_dir: Utf16String,
    pub size_bytes: f64,
    pub modified_ms: f64,
    pub first_prompt: Option<Utf16String>,
    pub last_prompt: Option<Utf16String>,
}

impl From<History> for OfficeOmpHistory {
    fn from(row: History) -> Self {
        Self {
            session_id: row.session_id.into(),
            working_dir: row.working_dir.into(),
            size_bytes: row.size_bytes as f64,
            modified_ms: row.modified_ms,
            first_prompt: row.first_prompt.map(Into::into),
            last_prompt: row.last_prompt.map(Into::into),
        }
    }
}

#[napi]
pub fn office_omp_history(home: Utf16String) -> AsyncTask<ReadHistory> {
    AsyncTask::new(ReadHistory(home.to_vec()))
}

pub struct ReadHistory(Vec<u16>);

impl Task for ReadHistory {
    type Output = Vec<History>;
    type JsValue = Vec<OfficeOmpHistory>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(omp::history(&self.0))
    }

    fn resolve(&mut self, _env: Env, rows: Self::Output) -> Result<Self::JsValue> {
        Ok(rows.into_iter().map(Into::into).collect())
    }
}
