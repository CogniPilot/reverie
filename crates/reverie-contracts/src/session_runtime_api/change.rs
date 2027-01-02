//! Closed inputs to an original session's runtime transaction. The session ID stays with the owner.
use super::legacy_options::ThreadKey;
use reverie_core::session_environment::EnvEntry;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeRequest {
    pub mode: Vec<u16>,
    pub accepts_prompts: bool,
    pub source: Vec<u16>,
    pub previous_legacy_field: Option<Vec<u16>>,
    pub legacy: Option<LegacyRecipe>,
    pub subscription: Option<String>,
    pub custom_model: Option<String>,
    pub model: Option<Vec<u16>>,
    pub effort: Option<Vec<u16>>,
    pub effort_field: Option<Vec<u16>>,
    pub environment: Vec<EnvEntry>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacyRecipe {
    pub field: Vec<u16>,
    pub thread_key: ThreadKey,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountRefresh {
    pub mode: Vec<u16>,
    pub source: Vec<u16>,
    pub subscription: Option<String>,
    pub environment: Vec<EnvEntry>,
}
