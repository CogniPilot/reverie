//! Wire values for the application-owned initial launch transaction.
use super::OfficeSessionRuntime;
use crate::node::session_environment::OfficeSessionEnvironment;
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_application::office_sessions::runtime::initialization::{
    InitialLaunchSettings, InitialOverride, InitialProvider, LaunchSeed,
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
    pub model: Option<Utf16String>,
    pub claude_mode: Option<Utf16String>,
    pub allowed_tools: Option<Utf16String>,
    pub providers: Vec<OfficeInitialProvider>,
    pub overrides: Vec<OfficeInitialOverride>,
    pub effort: Option<Utf16String>,
    pub advisor_model: Option<Utf16String>,
}

#[napi]
pub struct OfficeLaunchSeed(LaunchSeed);

#[napi]
pub fn office_seed_session_launch(
    runtime: &mut OfficeSessionRuntime,
    environment: &mut OfficeSessionEnvironment,
    settings: OfficeInitialLaunch,
) -> Result<OfficeLaunchSeed> {
    let settings = InitialLaunchSettings {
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
    };
    runtime
        .owner
        .seed_launch(environment.state_mut(), settings)
        .map(OfficeLaunchSeed)
        .map_err(|error| Error::from_reason(error.message()))
}

#[napi]
impl OfficeLaunchSeed {
    #[napi]
    pub fn finish(&mut self, runtime: &mut OfficeSessionRuntime) -> bool {
        self.0.finish(&mut runtime.owner)
    }
}
