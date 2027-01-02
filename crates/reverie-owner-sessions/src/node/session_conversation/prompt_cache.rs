//! Node error and wire adaptation for the application's cached-prefix report.
use super::OfficeSessionConversation;
use napi::{Error, Result};
use napi_derive::napi;

#[napi]
impl OfficeSessionConversation {
    #[napi]
    pub fn restore_prompt_cache(&mut self, json: String) -> Result<()> {
        self.owner
            .restore_prompt_cache(&json)
            .map_err(|error| Error::from_reason(error.message()))
    }

    #[napi]
    pub fn prompt_cache_json(&self) -> Option<String> {
        self.owner.prompt_cache_json()
    }

    #[napi]
    pub fn report_prompt_cache(&mut self, json: String, now: f64) -> Result<bool> {
        self.owner
            .report_prompt_cache(&json, now)
            .map_err(|error| Error::from_reason(error.message()))
    }
}
