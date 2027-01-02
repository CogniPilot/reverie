//! Node values for the application-owned runtime replacement and rollback.
use super::OfficeSessionRuntime;
use crate::node::{
    session_conversation::OfficeSessionConversation,
    session_environment::{OfficeEnvEntry, OfficeSessionEnvironment, entries},
    session_identity::OfficeSessionSource,
};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_application::office_sessions::runtime::change::{AccountRefresh, RuntimeChange};

pub mod recipe;
use recipe::OfficeRuntimeRecipe;

#[napi]
pub struct OfficeRuntimeChange(RuntimeChange);

#[napi(object, object_to_js = false)]
pub struct OfficeRuntimeAccountRefresh {
    pub mode: Utf16String,
    pub source: Utf16String,
    pub subscription: Option<String>,
    pub environment: Vec<OfficeEnvEntry>,
}

#[napi]
impl OfficeSessionRuntime {
    #[napi]
    pub fn begin_assigned_runtime_change(
        &self,
        source: &OfficeSessionSource,
        environment: &OfficeSessionEnvironment,
        conversation: &OfficeSessionConversation,
    ) -> OfficeRuntimeChange {
        OfficeRuntimeChange(self.owner.begin_runtime_change(
            source.shared().assignment(),
            environment.state(),
            &conversation.owner,
        ))
    }
}

#[napi]
impl OfficeRuntimeChange {
    #[napi]
    pub fn replace_recipe(
        &mut self,
        runtime: &mut OfficeSessionRuntime,
        environment: &mut OfficeSessionEnvironment,
        conversation: &mut OfficeSessionConversation,
        recipe: OfficeRuntimeRecipe,
    ) -> Result<()> {
        self.0
            .replace_recipe(
                &mut runtime.owner,
                environment.state_mut(),
                &mut conversation.owner,
                recipe.into(),
            )
            .map_err(|error| Error::from_reason(error.message()))
    }

    #[napi]
    pub fn refresh_account(
        &mut self,
        runtime: &OfficeSessionRuntime,
        environment: &mut OfficeSessionEnvironment,
        request: OfficeRuntimeAccountRefresh,
    ) -> Result<()> {
        self.0
            .refresh_account(
                &runtime.owner,
                environment.state_mut(),
                AccountRefresh {
                    mode: request.mode.to_vec(),
                    source: request.source.to_vec(),
                    subscription: request.subscription,
                    environment: entries(request.environment),
                },
            )
            .map_err(|error| Error::from_reason(error.message()))
    }

    #[napi]
    pub fn rollback(
        &mut self,
        runtime: &mut OfficeSessionRuntime,
        environment: &mut OfficeSessionEnvironment,
        conversation: &mut OfficeSessionConversation,
    ) -> bool {
        self.0.rollback(
            &mut runtime.owner,
            environment.state_mut(),
            &mut conversation.owner,
        )
    }
}
