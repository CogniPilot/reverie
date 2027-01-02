//! Decode launch inputs for the shared session constructor.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::terminal_lane_v1::session_graph::{
    InitialLaunchSettings, InitialOverride, InitialProvider,
};

#[napi(object, object_to_js = false)]
pub struct OfficeInitialProvider {
    pub field: Utf16String,
    pub json: Option<String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeInitialOverride {
    pub key: Utf16String,
    pub value: Option<Utf16String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeInitialLaunch {
    pub subscription: Option<String>,
    pub content_key: Option<Utf16String>,
    pub config_content_env: bool,
    pub model: Option<Utf16String>,
    pub claude_mode: Option<Utf16String>,
    pub allowed_tools: Option<Utf16String>,
    pub providers: Vec<OfficeInitialProvider>,
    pub overrides: Vec<OfficeInitialOverride>,
    pub effort: Option<Utf16String>,
    pub advisor_model: Option<Utf16String>,
}

impl From<OfficeInitialLaunch> for InitialLaunchSettings {
    fn from(settings: OfficeInitialLaunch) -> Self {
        Self {
            subscription: settings.subscription,
            content_key: settings.content_key.map(|value| value.to_vec()),
            config_content_env: settings.config_content_env,
            model: settings.model.map(|value| value.to_vec()),
            claude_mode: settings.claude_mode.map(|value| value.to_vec()),
            allowed_tools: settings.allowed_tools.map(|value| value.to_vec()),
            providers: settings
                .providers
                .into_iter()
                .map(|entry| InitialProvider {
                    field: entry.field.to_vec(),
                    json: entry.json,
                })
                .collect(),
            overrides: settings
                .overrides
                .into_iter()
                .map(|entry| InitialOverride {
                    key: entry.key.to_vec(),
                    value: entry.value.map(|value| value.to_vec()),
                })
                .collect(),
            effort: settings.effort.map(|value| value.to_vec()),
            advisor_model: settings.advisor_model.map(|value| value.to_vec()),
        }
    }
}
