//! Async admission for an explicit Claude resume, after the Office authorizes its conversation.
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::claude_resume::{Root, resume};

#[napi(object, object_to_js = false)]
pub struct OfficeClaudeResumeRoot {
    pub account: String,
    pub projects: String,
}

#[napi]
pub fn office_inspect_claude_resume(
    id: Utf16String,
    target: String,
    roots: Vec<OfficeClaudeResumeRoot>,
    stamp: Option<String>,
) -> Result<AsyncTask<InspectResume>> {
    let stamp = stamp
        .map(|value| value.parse::<u64>())
        .transpose()
        .map_err(|_| Error::from_reason("The transcript refresh requires a numeric timestamp"))?;
    Ok(AsyncTask::new(InspectResume {
        id: id.to_vec(),
        target,
        roots: roots
            .into_iter()
            .map(|root| Root {
                account: root.account,
                projects: root.projects.into(),
            })
            .collect(),
        stamp,
    }))
}

pub struct InspectResume {
    id: Vec<u16>,
    target: String,
    roots: Vec<Root>,
    stamp: Option<u64>,
}

impl Task for InspectResume {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<Self::Output> {
        resume(&self.id, &self.target, &self.roots, self.stamp)
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, wire: Self::Output) -> Result<Self::JsValue> {
        Ok(wire)
    }
}
