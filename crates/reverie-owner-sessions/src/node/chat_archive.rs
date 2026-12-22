//! Temporary Node transport for the native weekly chat archive.
use napi::{Env, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_store::chat_archive::{Archive, ArchivedMessage, LegacyBatch, Week, chat_calendar};
use serde::Deserialize;
use std::{fmt::Display, sync::Arc};

#[napi(object)]
pub struct ChatCalendar {
    pub day: String,
    pub week: String,
}

#[napi]
pub fn office_chat_calendar(at: f64, time_zone: Option<String>) -> napi::Result<ChatCalendar> {
    if !at.is_finite() {
        return Err(napi::Error::from_reason("Invalid chat timestamp"));
    }
    let calendar =
        chat_calendar(at as i64, time_zone.as_deref().unwrap_or("UTC")).map_err(native_error)?;
    Ok(ChatCalendar {
        day: calendar.day,
        week: calendar.week,
    })
}

#[napi]
pub struct OfficeChatArchive {
    archive: Arc<Archive>,
}

impl OfficeChatArchive {
    pub(super) fn selected(&self) -> &Arc<Archive> {
        &self.archive
    }
}

#[napi]
impl OfficeChatArchive {
    #[napi(constructor)]
    pub fn new(directory: String) -> Self {
        Self {
            archive: Arc::new(Archive::new(directory.into())),
        }
    }

    #[napi]
    pub fn append(&self, week: String, lines: Vec<String>) -> napi::Result<()> {
        let week = Week::parse(&week).map_err(native_error)?;
        self.archive.append(&week, &lines).map_err(native_error)
    }

    #[napi]
    pub fn append_legacy(&self, batches: String) -> napi::Result<AsyncTask<ArchiveTask>> {
        #[derive(Deserialize)]
        struct Batch {
            week: String,
            messages: Vec<ArchivedMessage>,
        }
        let batches: Vec<Batch> = serde_json::from_str(&batches).map_err(native_error)?;
        let batches = batches
            .into_iter()
            .map(|batch| {
                Ok(LegacyBatch {
                    week: Week::parse(&batch.week)?,
                    messages: batch.messages,
                })
            })
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(native_error)?;
        Ok(AsyncTask::new(ArchiveTask::Append {
            archive: self.archive.clone(),
            batches,
        }))
    }

    #[napi]
    pub fn sweep(&self, day: String, week: String) -> napi::Result<AsyncTask<ArchiveTask>> {
        let week = Week::parse(&week).map_err(native_error)?;
        Ok(AsyncTask::new(ArchiveTask::Sweep {
            archive: self.archive.clone(),
            day,
            week,
        }))
    }
}

pub enum ArchiveTask {
    Append {
        archive: Arc<Archive>,
        batches: Vec<LegacyBatch>,
    },
    Sweep {
        archive: Arc<Archive>,
        day: String,
        week: Week,
    },
}

impl Task for ArchiveTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        match self {
            Self::Append { archive, batches } => {
                archive
                    .append_legacy(std::mem::take(batches))
                    .map_err(native_error)?;
                Ok(String::new())
            }
            Self::Sweep { archive, day, week } => {
                let report = archive.sweep(day, week).map_err(native_error)?;
                serde_json::to_string(&report).map_err(native_error)
            }
        }
    }

    fn resolve(&mut self, _env: Env, output: String) -> napi::Result<Self::JsValue> {
        Ok(output)
    }
}

fn native_error(error: impl Display) -> napi::Error {
    napi::Error::from_reason(error.to_string())
}
