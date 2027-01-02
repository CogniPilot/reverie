//! Resolve transient CLI configuration before the first session view escapes.
use super::{InitialLaunchSettings, RuntimeOwner, SessionEnvironment};
use crate::office_sessions::{creation::CreationError, runtime::change::decode_subscription};
use reverie_contracts::{
    cli_launch::ConfigContent,
    js_json::{self, Object, Value},
};

impl RuntimeOwner {
    pub(in crate::office_sessions) fn initialize_launch(
        mut self,
        mut settings: InitialLaunchSettings,
    ) -> Result<(Self, SessionEnvironment), CreationError> {
        let subscription = settings
            .subscription
            .take()
            .map(decode_subscription)
            .transpose()
            .map_err(|_| CreationError::InvalidLaunch)?;
        let supply_default = settings.config_content_env
            && subscription
                .as_ref()
                .and_then(|profile| profile.provider())
                .is_some_and(|provider| provider.iter().copied().eq("openai".encode_utf16()));
        self.runtime
            .borrow_mut()
            .launch_mut()
            .set_subscription(subscription);
        let content_key = settings.content_key.take().filter(|key| !key.is_empty());
        let mut environment = SessionEnvironment::default();
        let mut seed = self
            .seed_launch(&mut environment, settings)
            .map_err(|_| CreationError::InvalidLaunch)?;
        if supply_default {
            let key = units("OPENCODE_CONFIG_CONTENT");
            if environment.get(&key).is_none() {
                environment.update(
                    Vec::new(),
                    vec![(key, units(r#"{"model":"openai/gpt-5.4"}"#))],
                );
            }
        }
        if let Some(key) = content_key {
            self.apply_content(&mut environment, key)?;
        }
        if !seed.finish(&mut self) {
            return Err(CreationError::LaunchChanged);
        }
        Ok((self, environment))
    }

    fn apply_content(
        &self,
        environment: &mut SessionEnvironment,
        key: Vec<u16>,
    ) -> Result<(), CreationError> {
        let options = self.provider_options(&units("openCodeConfig"));
        let config = match options
            .as_deref()
            .map(|json| js_json::parse_unique(json, 128))
            .transpose()
        {
            Ok(Some(Value::Object(object))) => object,
            Ok(_) => Object::default(),
            Err(_) => return Err(CreationError::InvalidLaunch),
        };
        let rendered = ConfigContent {
            configured: field(&config, "configContent")?,
            selected: environment.get(&key),
            allow_tools: config.get("autoAllowTools").is_some_and(js_json::truthy),
            model: field(&config, "model")?,
        }
        .render()
        .map_err(|_| CreationError::InvalidContent)?;
        if let Some(content) = rendered {
            environment.update(Vec::new(), vec![(key, units(&content))]);
        }
        Ok(())
    }
}

fn field<'a>(config: &'a Object, key: &str) -> Result<Option<&'a [u16]>, CreationError> {
    match config.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        _ => Err(CreationError::InvalidLaunch),
    }
}

fn units(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}
