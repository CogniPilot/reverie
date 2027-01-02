//! Launch projections and coupled environment edits belong to the runtime owner.
#[cfg(test)]
mod tests;
use super::{
    RuntimeOwner,
    change::{RuntimeChangeError, decode_local_model, decode_subscription},
};
use reverie_contracts::{cli_launch::project_session_launch_options, js_json};
use reverie_core::{
    session_environment::{EnvEntry, SessionEnvironment},
    session_terminal::runtime::launch::{LaunchText, source::LocalModel},
};
use std::sync::Arc;

impl RuntimeOwner {
    pub fn launch_text(&self, field: LaunchText) -> Option<Vec<u16>> {
        self.runtime
            .borrow()
            .launch()
            .text(field)
            .map(<[u16]>::to_vec)
    }

    pub fn set_launch_text(&mut self, field: LaunchText, value: Option<Vec<u16>>) {
        self.runtime
            .borrow_mut()
            .launch_mut()
            .set_text(field, value);
    }

    pub fn provider_options(&self, field: &[u16]) -> Option<String> {
        self.runtime
            .borrow()
            .launch()
            .provider(field)
            .map(str::to_owned)
    }

    pub fn provider_launch_options(
        &self,
        custom: bool,
        field: Option<&[u16]>,
    ) -> Result<String, RuntimeChangeError> {
        project_session_launch_options(self.runtime.borrow().launch(), custom, field)
            .map_err(|_| RuntimeChangeError::InvalidOptions)
    }

    pub fn set_provider_options(
        &mut self,
        field: Vec<u16>,
        json: Option<String>,
    ) -> Result<(), RuntimeChangeError> {
        let value = json.map(valid_json).transpose()?;
        self.runtime
            .borrow_mut()
            .launch_mut()
            .set_provider(field, value);
        Ok(())
    }

    pub fn custom_model_options(&self) -> Option<String> {
        self.runtime
            .borrow()
            .launch()
            .custom_model()
            .map(|model| model.document().to_owned())
    }

    pub fn replace_custom_model(
        &mut self,
        environment: &mut SessionEnvironment,
        json: Option<String>,
        assign: Vec<EnvEntry>,
    ) -> Result<Option<LocalModel>, RuntimeChangeError> {
        let value = json.map(decode_local_model).transpose()?;
        Ok(self
            .runtime
            .borrow_mut()
            .launch_mut()
            .replace_custom_model(environment, value, assign))
    }

    pub fn subscription_profile(&self) -> Option<String> {
        self.runtime
            .borrow()
            .launch()
            .subscription()
            .map(str::to_owned)
    }

    pub fn set_subscription_profile(
        &mut self,
        json: Option<String>,
    ) -> Result<(), RuntimeChangeError> {
        let subscription = json.map(decode_subscription).transpose()?;
        self.runtime
            .borrow_mut()
            .launch_mut()
            .set_subscription(subscription);
        Ok(())
    }
}

pub(super) fn valid_json(json: String) -> Result<Arc<str>, RuntimeChangeError> {
    js_json::parse_unique(&json, 128).map_err(|_| RuntimeChangeError::InvalidOptions)?;
    Ok(json.into())
}
