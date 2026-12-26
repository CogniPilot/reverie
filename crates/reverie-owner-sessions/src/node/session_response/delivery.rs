//! Transport for exact delivery receipts from a Claude transcript.
use napi::{
    Env, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::{
    claude_delivery::Mark, claude_selection::unique_receipt_path,
};
use std::{collections::HashSet, path::PathBuf};

#[napi]
pub fn office_locate_claude_delivery(projects: String, conversation: String) -> AsyncTask<Locate> {
    AsyncTask::new(Locate(projects.into(), conversation))
}

pub struct Locate(PathBuf, String);

impl Task for Locate {
    type Output = Option<String>;
    type JsValue = Option<String>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(unique_receipt_path(&self.0, &self.1)
            .and_then(|path| path.into_os_string().into_string().ok()))
    }

    fn resolve(&mut self, _env: Env, path: Self::Output) -> Result<Self::JsValue> {
        Ok(path)
    }
}

#[napi]
pub fn office_mark_claude_delivery(path: String) -> AsyncTask<Capture> {
    AsyncTask::new(Capture(path.into()))
}

pub struct Capture(PathBuf);

impl Task for Capture {
    type Output = Option<Mark>;
    type JsValue = Option<OfficeClaudeDeliveryMark>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(Mark::capture(std::mem::take(&mut self.0)))
    }

    fn resolve(&mut self, _env: Env, mark: Self::Output) -> Result<Self::JsValue> {
        Ok(mark.map(OfficeClaudeDeliveryMark))
    }
}

#[napi]
pub struct OfficeClaudeDeliveryMark(Mark);

#[napi]
impl OfficeClaudeDeliveryMark {
    #[napi(getter)]
    pub fn offset(&self) -> f64 {
        self.0.offset() as f64
    }

    #[napi]
    pub fn find(&self, line: Utf16String, consumed: Vec<f64>) -> AsyncTask<FindTurn> {
        AsyncTask::new(FindTurn {
            mark: self.0.clone(),
            line: line.to_vec(),
            consumed: consumed
                .into_iter()
                .filter(|position| {
                    (0.0..=9_007_199_254_740_991.0).contains(position) && position.fract() == 0.0
                })
                .map(|position| position as u64)
                .collect(),
        })
    }
}

pub struct FindTurn {
    mark: Mark,
    line: Vec<u16>,
    consumed: HashSet<u64>,
}

impl Task for FindTurn {
    type Output = Option<u64>;
    type JsValue = Option<f64>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(self.mark.delivered(&self.line, &self.consumed))
    }

    fn resolve(&mut self, _env: Env, turn: Self::Output) -> Result<Self::JsValue> {
        Ok(turn.map(|position| position as f64))
    }
}
