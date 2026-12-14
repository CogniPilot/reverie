//! Temporary Node transport for the native weekly chat archive.
use napi::{Env, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_store::chat_archive::{
    self, Archive, ArchiveReader, ArchivedMessage, LegacyBatch, Week,
};
use serde::Deserialize;
use std::{fmt::Display, path::Path, sync::Arc};

#[napi]
pub struct OfficeChatArchive {
    archive: Arc<Archive>,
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

#[napi]
pub struct OfficeChatArchiveReader {
    contents: Option<ArchiveReader>,
}

#[napi]
impl OfficeChatArchiveReader {
    #[napi(factory)]
    pub fn open(directory: String, plain_only: bool) -> napi::Result<Self> {
        let contents =
            chat_archive::read_files(Path::new(&directory), plain_only).map_err(native_error)?;
        Ok(Self {
            contents: Some(contents),
        })
    }

    #[napi]
    pub fn read_file(&mut self) -> napi::Result<Option<String>> {
        self.contents
            .as_mut()
            .and_then(Iterator::next)
            .transpose()
            .map_err(native_error)
    }

    #[napi]
    pub fn close(&mut self) {
        self.contents = None;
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
