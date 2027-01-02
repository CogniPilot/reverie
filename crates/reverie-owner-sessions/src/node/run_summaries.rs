//! Node transport for the application-owned run-summary registry.
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_application::office_sessions::run_summaries::{RunSummaries, RunSummary};

#[napi]
#[derive(Default)]
pub struct OfficeRunSummaries(RunSummaries);

#[napi]
impl OfficeRunSummaries {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn size(&self) -> u32 {
        self.0.size()
    }

    #[napi]
    pub fn open(
        &mut self,
        id: Utf16String,
        name: Utf16String,
        now: f64,
        replace: bool,
    ) -> OfficeRunSummary {
        OfficeRunSummary(self.0.open(id.to_vec(), name.to_vec(), now, replace))
    }

    #[napi]
    pub fn get(&self, id: Utf16String) -> Option<OfficeRunSummary> {
        self.0.get(&id).map(OfficeRunSummary)
    }

    #[napi]
    pub fn ids(&self) -> Vec<Utf16String> {
        self.0.ids().into_iter().map(Into::into).collect()
    }

    #[napi]
    pub fn finish(&mut self, id: Utf16String, now: f64) -> Result<()> {
        self.0.finish(&id, now).map_err(Error::from_reason)
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// A handle binds to one original run, including after registry replacement.
#[napi]
pub struct OfficeRunSummary(RunSummary);

#[napi]
impl OfficeRunSummary {
    #[napi]
    pub fn summary_json(&self, now: f64) -> Result<String> {
        self.0.summary_json(now).map_err(Error::from_reason)
    }

    #[napi]
    pub fn recent_json(&self, count: u32) -> Result<String> {
        self.0.recent_json(count).map_err(Error::from_reason)
    }

    #[napi]
    pub fn set_name(&self, name: Utf16String) -> Result<()> {
        self.0.set_name(name.to_vec()).map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_activity(&self, active: bool, now: f64) -> Result<()> {
        self.0
            .record_activity(active, now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_tokens(&self, input: f64, output: f64, now: f64) -> Result<()> {
        self.0
            .record_tokens(input, output, now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_maintenance(
        &self,
        compact: bool,
        tokens: f64,
        threshold: f64,
        now: f64,
    ) -> Result<()> {
        self.0
            .record_maintenance(compact, tokens, threshold, now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_start(&self, mode: Utf16String, directory: Utf16String, now: f64) -> Result<()> {
        self.0
            .record_start(mode.to_vec(), directory.to_vec(), now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_error(
        &self,
        title: Utf16String,
        details: Option<Utf16String>,
        now: f64,
    ) -> Result<()> {
        self.0
            .record_error(title.to_vec(), details.map(|text| text.to_vec()), now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_hook(
        &self,
        event: Utf16String,
        details: Option<Utf16String>,
        metadata_json: String,
        now: f64,
    ) -> Result<()> {
        self.0
            .record_hook(
                event.to_vec(),
                details.map(|text| text.to_vec()),
                metadata_json,
                now,
            )
            .map_err(Error::from_reason)
    }
}

#[cfg(test)]
mod tests;
