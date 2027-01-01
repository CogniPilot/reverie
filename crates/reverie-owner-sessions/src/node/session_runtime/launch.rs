//! Node values for the application-owned provider launch settings.
use super::OfficeSessionRuntime;
use crate::node::session_environment::{OfficeEnvEntry, OfficeSessionEnvironment, entries};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_core::session_terminal::runtime::launch::LaunchText;

#[napi(string_enum = "kebab-case")]
pub enum OfficeLaunchText {
    Model,
    ClaudeMode,
    AllowedTools,
    Effort,
    AdvisorModel,
}

#[napi(object, object_from_js = false)]
pub struct OfficeCustomModelRemoval {
    pub removed_env_keys: Vec<Utf16String>,
    pub previous_config_dir: Option<Utf16String>,
}

impl From<OfficeLaunchText> for LaunchText {
    fn from(field: OfficeLaunchText) -> Self {
        match field {
            OfficeLaunchText::Model => Self::Model,
            OfficeLaunchText::ClaudeMode => Self::ClaudeMode,
            OfficeLaunchText::AllowedTools => Self::AllowedTools,
            OfficeLaunchText::Effort => Self::Effort,
            OfficeLaunchText::AdvisorModel => Self::AdvisorModel,
        }
    }
}

#[napi]
impl OfficeSessionRuntime {
    #[napi]
    pub fn launch_text(&self, field: OfficeLaunchText) -> Option<Utf16String> {
        self.owner.launch_text(field.into()).map(Into::into)
    }

    #[napi]
    pub fn set_launch_text(&mut self, field: OfficeLaunchText, value: Option<Utf16String>) {
        self.owner
            .set_launch_text(field.into(), value.map(|value| value.to_vec()));
    }

    #[napi]
    pub fn provider_options(&self, field: Utf16String) -> Option<String> {
        self.owner.provider_options(&field)
    }

    #[napi]
    pub fn provider_launch_options(
        &self,
        use_custom_model: bool,
        field: Option<Utf16String>,
    ) -> Result<String> {
        self.owner
            .provider_launch_options(use_custom_model, field.as_deref())
            .map_err(|error| Error::from_reason(error.message()))
    }

    #[napi]
    pub fn set_provider_options(&mut self, field: Utf16String, json: Option<String>) -> Result<()> {
        self.owner
            .set_provider_options(field.to_vec(), json)
            .map_err(|error| Error::from_reason(error.message()))
    }

    #[napi(getter)]
    pub fn custom_model_options(&self) -> Option<String> {
        self.owner.custom_model_options()
    }

    #[napi]
    pub fn replace_custom_model(
        &mut self,
        environment: &mut OfficeSessionEnvironment,
        json: Option<String>,
        assign: Vec<OfficeEnvEntry>,
    ) -> Result<OfficeCustomModelRemoval> {
        let previous = self
            .owner
            .replace_custom_model(environment.state_mut(), json, entries(assign))
            .map_err(|error| Error::from_reason(error.message()))?;
        Ok(OfficeCustomModelRemoval {
            removed_env_keys: previous.as_ref().map_or_else(Vec::new, |model| {
                model
                    .environment_keys()
                    .iter()
                    .cloned()
                    .map(Into::into)
                    .collect()
            }),
            previous_config_dir: previous
                .as_ref()
                .and_then(|model| model.config_dir())
                .map(|path| path.to_vec().into()),
        })
    }

    #[napi(getter)]
    pub fn subscription_profile(&self) -> Option<String> {
        self.owner.subscription_profile()
    }

    #[napi]
    pub fn set_subscription_profile(&mut self, json: Option<String>) -> Result<()> {
        self.owner
            .set_subscription_profile(json)
            .map_err(|error| Error::from_reason(error.message()))
    }
}
