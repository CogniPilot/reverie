//! Node transport for the native session settings HTTP contract.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_contracts::session_settings_api::{
    MAX_SESSION_NAME_UNITS, PROJECT, SELECTION, Setting,
};

#[napi]
pub fn office_session_name_limit() -> u32 {
    MAX_SESSION_NAME_UNITS
}

#[napi(object, object_from_js = false)]
pub struct OfficeSessionSettingRoute {
    pub setting: String,
    pub method: String,
    pub path: String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSessionSettingsHttp {
    pub routes: Vec<OfficeSessionSettingRoute>,
    pub selection: String,
    pub project: String,
}

#[napi]
pub fn office_session_settings_http() -> OfficeSessionSettingsHttp {
    OfficeSessionSettingsHttp {
        routes: Setting::ALL
            .into_iter()
            .map(|setting| OfficeSessionSettingRoute {
                setting: setting.key().into(),
                method: setting.method().into(),
                path: setting.registered_path(),
            })
            .collect(),
        selection: SELECTION.into(),
        project: PROJECT.into(),
    }
}

#[napi]
pub fn office_decode_session_setting(setting: String, body: String) -> Option<String> {
    Setting::parse(&setting)?.decode(&body)
}

#[napi]
pub fn office_session_setting_reply(
    setting: String,
    outcome: String,
    payload: String,
) -> Result<String> {
    Setting::parse(&setting)
        .and_then(|setting| setting.reply(&outcome, &payload, false))
        .map(|reply| reply.body)
        .ok_or_else(|| Error::from_reason("Invalid session setting outcome"))
}
