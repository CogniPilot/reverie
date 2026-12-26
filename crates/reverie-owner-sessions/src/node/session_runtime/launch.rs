//! Native binding for the runtime's stored provider launch options.
use super::OfficeSessionRuntime;
use crate::node::session_environment::{OfficeEnvEntry, OfficeSessionEnvironment};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::{cli_launch::project_session_launch_options, js_json};
use reverie_core::session_terminal::runtime::{
    Runtime,
    launch::{
        LaunchText,
        source::{LocalModel, Subscription},
    },
};
use std::sync::Arc;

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
        self.runtime
            .borrow()
            .launch()
            .text(field.into())
            .map(|units| units.to_vec().into())
    }

    #[napi]
    pub fn set_launch_text(&mut self, field: OfficeLaunchText, value: Option<Utf16String>) {
        self.runtime
            .borrow_mut()
            .launch_mut()
            .set_text(field.into(), value.map(|value| value.to_vec()));
    }

    #[napi]
    pub fn provider_options(&self, field: Utf16String) -> Option<String> {
        self.runtime
            .borrow()
            .launch()
            .provider(&field)
            .map(str::to_owned)
    }

    #[napi]
    pub fn provider_launch_options(
        &self,
        use_custom_model: bool,
        field: Option<Utf16String>,
    ) -> Result<String> {
        let runtime = self.runtime.borrow();
        project_session_launch_options(runtime.launch(), use_custom_model, field.as_deref())
            .map_err(|_| invalid())
    }

    #[napi]
    pub fn set_provider_options(&mut self, field: Utf16String, json: Option<String>) -> Result<()> {
        let value = json.map(valid_json).transpose()?;
        self.runtime
            .borrow_mut()
            .launch_mut()
            .set_provider(field.to_vec(), value);
        Ok(())
    }

    #[napi(getter)]
    pub fn custom_model_options(&self) -> Option<String> {
        self.runtime
            .borrow()
            .launch()
            .custom_model()
            .map(|model| model.document().to_owned())
    }

    #[napi]
    pub fn replace_custom_model(
        &mut self,
        environment: &mut OfficeSessionEnvironment,
        json: Option<String>,
        assign: Vec<OfficeEnvEntry>,
    ) -> Result<OfficeCustomModelRemoval> {
        let value = json.map(decode_local_model).transpose()?;
        Ok(replace_custom_model(
            &mut self.runtime.borrow_mut(),
            environment,
            value,
            assign,
        ))
    }

    #[napi(getter)]
    pub fn subscription_profile(&self) -> Option<String> {
        self.runtime
            .borrow()
            .launch()
            .subscription()
            .map(str::to_owned)
    }

    #[napi]
    pub fn set_subscription_profile(&mut self, json: Option<String>) -> Result<()> {
        let subscription = json.map(decode_subscription).transpose()?;
        self.runtime
            .borrow_mut()
            .launch_mut()
            .set_subscription(subscription);
        Ok(())
    }
}

pub(super) fn decode_subscription(json: String) -> Result<Subscription> {
    let value = js_json::parse_unique(&json, 128).map_err(|_| invalid())?;
    Ok(Subscription::new(
        json.into(),
        text_property(&value, "id"),
        text_property(&value, "provider"),
    ))
}

pub(in crate::node) fn replace_custom_model(
    runtime: &mut Runtime,
    environment: &mut OfficeSessionEnvironment,
    model: Option<LocalModel>,
    assign: Vec<OfficeEnvEntry>,
) -> OfficeCustomModelRemoval {
    let previous = runtime.launch().custom_model();
    let keys = previous.map_or_else(Vec::new, |model| model.environment_keys().to_vec());
    let removal = OfficeCustomModelRemoval {
        removed_env_keys: keys.iter().cloned().map(Into::into).collect(),
        previous_config_dir: previous
            .and_then(LocalModel::config_dir)
            .map(|path| path.to_vec().into()),
    };
    environment.update_entries(keys, assign);
    runtime.launch_mut().set_custom_model(model);
    removal
}

pub(in crate::node) fn decode_local_model(json: String) -> Result<LocalModel> {
    let value = js_json::parse_unique(&json, 128).map_err(|_| invalid())?;
    let endpoint = js_json::truthy(&value).then(|| {
        text_property(&value, "endpointId").unwrap_or_else(|| "undefined".encode_utf16().collect())
    });
    Ok(LocalModel::new(
        json.into(),
        endpoint,
        custom_model_keys(&value)?,
        text_property(&value, "configDir"),
        text_property(&value, "launchModel").filter(|model| !model.is_empty()),
    ))
}

fn custom_model_keys(value: &js_json::Value) -> Result<Vec<Vec<u16>>> {
    let js_json::Value::Object(object) = value else {
        return Ok(Vec::new());
    };
    match object.get("envKeys") {
        None | Some(js_json::Value::Null) => Ok(Vec::new()),
        Some(js_json::Value::Array(keys)) => keys
            .iter()
            .map(|key| match key {
                js_json::Value::String(units) => Ok(units.clone()),
                _ => Err(invalid()),
            })
            .collect(),
        _ => Err(invalid()),
    }
}

fn text_property(value: &js_json::Value, key: &str) -> Option<Vec<u16>> {
    let js_json::Value::Object(object) = value else {
        return None;
    };
    match object.get(key) {
        Some(js_json::Value::String(value)) => Some(value.clone()),
        _ => None,
    }
}

fn invalid() -> Error {
    Error::from_reason("Invalid provider launch options")
}

fn valid_json(json: String) -> Result<Arc<str>> {
    js_json::parse_unique(&json, 128).map_err(|_| invalid())?;
    Ok(json.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Utf16String {
        value.encode_utf16().collect::<Vec<_>>().into()
    }

    #[test]
    fn the_custom_model_changes_only_the_original_respawn_projection() {
        let mut runtime = OfficeSessionRuntime::new(text("pi"), true, None, None);
        let mut environment = OfficeSessionEnvironment::new();
        let saved = r#"{"model":"user-model","thinking":"low"}"#;
        runtime
            .set_provider_options(text("piConfig"), Some(saved.to_owned()))
            .unwrap();
        let initial = runtime.provider_launch_options(false, None).unwrap();
        runtime
            .replace_custom_model(
                &mut environment,
                Some(r#"{"endpointId":"local","launchModel":"custom/q"}"#.to_owned()),
                Vec::new(),
            )
            .unwrap();
        let respawn = runtime
            .provider_launch_options(true, Some(text("piConfig")))
            .unwrap();

        assert_eq!(
            runtime.provider_launch_options(false, None).unwrap(),
            initial
        );
        assert!(respawn.contains(r#""piConfig":{"model":"custom/q","thinking":"low"}"#));
        assert_eq!(
            runtime.provider_options(text("piConfig")).as_deref(),
            Some(saved)
        );
        runtime
            .replace_custom_model(&mut environment, None, Vec::new())
            .unwrap();
        assert_eq!(
            runtime
                .provider_launch_options(true, Some(text("piConfig")))
                .unwrap(),
            initial
        );
    }

    #[test]
    fn invalid_custom_model_keeps_the_previous_selection_and_environment() {
        let mut runtime = OfficeSessionRuntime::new(text("claude"), true, None, None);
        let mut environment = OfficeSessionEnvironment::new();
        let old = r#"{"endpointId":"original","envKeys":["HOME"],"configDir":"\ud800"}"#;
        let set_home = |value| {
            vec![OfficeEnvEntry {
                key: text("HOME"),
                value: text(value),
            }]
        };
        runtime
            .replace_custom_model(&mut environment, Some(old.to_owned()), set_home("/old"))
            .unwrap();
        let invalid = r#"{"endpointId":"new","envKeys":[false]}"#;
        assert!(
            runtime
                .replace_custom_model(&mut environment, Some(invalid.to_owned()), set_home("/new"))
                .is_err()
        );
        assert_eq!(runtime.custom_model_options().as_deref(), Some(old));
        assert_eq!(
            environment.get(text("HOME")).unwrap().to_vec(),
            text("/old").to_vec()
        );
        let removed = runtime
            .replace_custom_model(&mut environment, None, Vec::new())
            .unwrap();
        assert_eq!(removed.previous_config_dir.unwrap().to_vec(), vec![0xd800]);
        assert_eq!(removed.removed_env_keys[0].to_vec(), text("HOME").to_vec());
        assert!(environment.get(text("HOME")).is_none());
    }
}
