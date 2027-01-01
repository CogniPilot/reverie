//! Lossless Node values for the application's unchecked recipe request.
use crate::node::session_environment::{OfficeEnvEntry, entries};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::runtime::change::{LegacyRecipe, RecipeRequest};
use reverie_contracts::session_runtime_api::legacy_options::ThreadKey;

#[napi(object, object_to_js = false)]
pub struct OfficeRuntimeRecipe {
    pub session_id: Utf16String,
    pub mode: Utf16String,
    pub accepts_prompts: bool,
    pub source: Utf16String,
    pub previous_legacy_field: Option<Utf16String>,
    pub legacy: Option<OfficeLegacyRecipe>,
    pub subscription: Option<String>,
    pub custom_model: Option<String>,
    pub model: Option<Utf16String>,
    pub effort: Option<Utf16String>,
    pub effort_field: Option<Utf16String>,
    pub environment: Vec<OfficeEnvEntry>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeLegacyRecipe {
    pub field: Utf16String,
    pub thread_key: OfficeRecipeThreadKey,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRecipeThreadKey {
    ContinueSession,
    ResumeSessionId,
}

impl From<OfficeRecipeThreadKey> for ThreadKey {
    fn from(value: OfficeRecipeThreadKey) -> Self {
        match value {
            OfficeRecipeThreadKey::ContinueSession => Self::ContinueSession,
            OfficeRecipeThreadKey::ResumeSessionId => Self::ResumeSessionId,
        }
    }
}

impl From<OfficeRuntimeRecipe> for RecipeRequest {
    fn from(recipe: OfficeRuntimeRecipe) -> Self {
        Self {
            session_id: recipe.session_id.to_vec(),
            mode: recipe.mode.to_vec(),
            accepts_prompts: recipe.accepts_prompts,
            source: recipe.source.to_vec(),
            previous_legacy_field: recipe.previous_legacy_field.map(|field| field.to_vec()),
            legacy: recipe.legacy.map(|binding| LegacyRecipe {
                field: binding.field.to_vec(),
                thread_key: binding.thread_key.into(),
            }),
            subscription: recipe.subscription,
            custom_model: recipe.custom_model,
            model: recipe.model.map(|value| value.to_vec()),
            effort: recipe.effort.map(|value| value.to_vec()),
            effort_field: recipe.effort_field.map(|value| value.to_vec()),
            environment: entries(recipe.environment),
        }
    }
}
