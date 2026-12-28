//! Decode file batches on the native worker. The console can only drain them
//! in order while the original watcher still owns the read.
use super::{OfficeAgentRow, OfficeSubagentSources, transcript_path};
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::subagent_transcript::{Entry, Event, Publication};
use reverie_core::subagent_sources::ReadClaim;
use reverie_host::transcript_file::TranscriptFile;
use std::{path::PathBuf, sync::Arc};

const MAX_SAFE_POSITION: f64 = 9_007_199_254_740_991.0;

enum Input {
    Ready,
    File,
    Stream,
}

#[napi]
pub struct OfficeSubagentReadClaim(Arc<ReadClaim>, Input);

#[napi]
pub struct OfficeSubagentBatch {
    claim: Arc<ReadClaim>,
    entries: std::vec::IntoIter<Entry>,
    position: f64,
    more: bool,
}

#[napi]
impl OfficeSubagentBatch {
    #[napi(getter)]
    pub fn position(&self) -> f64 {
        self.position
    }

    #[napi(getter)]
    pub fn more(&self) -> bool {
        self.more
    }
}

#[napi]
impl OfficeSubagentReadClaim {
    #[napi(getter)]
    pub fn position(&self) -> f64 {
        self.0.position
    }

    /// Stream adapters deliver complete lines and report their own byte offsets.
    #[napi]
    pub fn parse_line(&mut self, line: String) -> Result<Option<OfficeSubagentBatch>> {
        if matches!(self.1, Input::File) {
            return Err(Error::from_reason("Already reading a transcript file"));
        }
        self.1 = Input::Stream;
        Ok(Entry::parse(&line).map(|entry| OfficeSubagentBatch {
            claim: Arc::clone(&self.0),
            entries: vec![entry].into_iter(),
            position: self.0.position,
            more: false,
        }))
    }
}

#[napi]
pub fn office_read_subagent_transcript(
    claim: &mut OfficeSubagentReadClaim,
) -> Result<AsyncTask<ReadTranscript>> {
    let position = claim.0.position;
    if !matches!(claim.1, Input::Ready)
        || !(0.0..=MAX_SAFE_POSITION).contains(&position)
        || position.fract() != 0.0
    {
        return Err(Error::from_reason("Invalid subagent transcript read"));
    }
    let path = transcript_path(
        String::from_utf16(claim.0.path())
            .map_err(|_| Error::from_reason("Invalid subagent transcript path"))?,
    )?;
    claim.1 = Input::File;
    Ok(AsyncTask::new(ReadTranscript(Arc::clone(&claim.0), path)))
}

pub struct ReadTranscript(Arc<ReadClaim>, PathBuf);

impl Task for ReadTranscript {
    type Output = OfficeSubagentBatch;
    type JsValue = OfficeSubagentBatch;

    fn compute(&mut self) -> Result<Self::Output> {
        let records = TranscriptFile::open(&self.1)
            .and_then(|mut transcript| transcript.records_at(self.0.position as u64))
            .map_err(|error| Error::from_reason(error.to_string()))?;
        let position = records.position as f64;
        if position > MAX_SAFE_POSITION {
            return Err(Error::from_reason(
                "Subagent transcript position is too large",
            ));
        }
        let entries: Vec<_> = records
            .lines
            .into_iter()
            .filter_map(|line| Entry::parse(&line))
            .collect();
        Ok(OfficeSubagentBatch {
            claim: Arc::clone(&self.0),
            entries: entries.into_iter(),
            position,
            more: records.more,
        })
    }

    fn resolve(&mut self, _env: Env, batch: Self::Output) -> Result<Self::JsValue> {
        Ok(batch)
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentPublication {
    pub agent_id: Utf16String,
    pub session_id: Utf16String,
    pub timestamp: Option<Utf16String>,
    pub update: Option<OfficeAgentRow>,
    pub opening_title: Option<Utf16String>,
    pub events: Vec<OfficeSubagentEvent>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentEvent {
    pub event: String,
    pub body: String,
    pub tool: Option<Utf16String>,
}

impl From<Event> for OfficeSubagentEvent {
    fn from(event: Event) -> Self {
        Self {
            event: event.event.into(),
            body: event.body,
            tool: event.tool.map(Into::into),
        }
    }
}

impl From<Publication> for OfficeSubagentPublication {
    fn from(entry: Publication) -> Self {
        Self {
            agent_id: entry.agent.into(),
            session_id: entry.session.into(),
            timestamp: entry.timestamp.map(Into::into),
            update: entry.update.as_ref().map(Into::into),
            opening_title: entry.opening_title.map(Into::into),
            events: entry.events.into_iter().map(Into::into).collect(),
        }
    }
}

#[napi]
impl OfficeSubagentSources {
    #[napi]
    pub fn begin_read(
        &mut self,
        path: Utf16String,
        generation: u32,
    ) -> Option<OfficeSubagentReadClaim> {
        self.0
            .begin_read(&path, generation)
            .map(|claim| OfficeSubagentReadClaim(Arc::new(claim), Input::Ready))
    }

    #[napi]
    pub fn finish_read(
        &mut self,
        claim: &OfficeSubagentReadClaim,
        position: Option<f64>,
    ) -> Option<bool> {
        claim.0.finish(&mut self.0, position)
    }

    #[napi]
    pub fn observe_entry(
        &mut self,
        batch: &mut OfficeSubagentBatch,
        now: f64,
    ) -> Option<OfficeSubagentPublication> {
        batch.claim.current(&self.0)?;
        let entry = batch.entries.next()?;
        entry
            .publish(&mut self.0, &batch.claim, now)
            .map(Into::into)
    }
}
