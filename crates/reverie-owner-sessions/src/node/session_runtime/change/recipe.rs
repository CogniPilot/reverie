//! Prepare and commit the native account, conversation and provider recipe.
use super::super::launch::decode_subscription;
use crate::node::{
    session_conversation::OfficeSessionConversation,
    session_environment::{OfficeEnvEntry, OfficeSessionEnvironment},
};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::session_runtime_api::legacy_options::{self, Departure, Rebind, ThreadKey};
use reverie_core::session_terminal::{
    conversation::{RuntimeScope, RuntimeSwitch},
    runtime::{
        Runtime, RuntimeSnapshot,
        launch::{LaunchText, source::Subscription},
    },
};
use std::sync::Arc;

#[napi(object, object_to_js = false)]
pub struct OfficeRuntimeRecipe {
    pub session_id: Utf16String,
    pub mode: Utf16String,
    pub accepts_prompts: bool,
    pub source: Utf16String,
    pub previous_legacy_field: Option<Utf16String>,
    pub legacy: Option<OfficeLegacyRecipe>,
    pub subscription: Option<String>,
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

pub(super) struct PreparedRecipe {
    conversation: OfficeSessionConversation,
    mode: Vec<u16>,
    accepts_prompts: bool,
    subscription: Option<Subscription>,
    model: Option<Vec<u16>>,
    effort: Option<Vec<u16>>,
    resume: Option<Vec<u16>>,
    legacy: Option<(Vec<u16>, Arc<str>)>,
    remove_env: Vec<Vec<u16>>,
    environment: Vec<OfficeEnvEntry>,
}

impl PreparedRecipe {
    pub(super) fn prepare(
        runtime: &Runtime,
        before: &RuntimeSnapshot,
        previous_conversation: &OfficeSessionConversation,
        conversation: &OfficeSessionConversation,
        recipe: OfficeRuntimeRecipe,
    ) -> Result<Self> {
        let change = conversation_change(before, &recipe)?;
        let subscription = recipe.subscription.map(decode_subscription).transpose()?;
        let mut next = conversation.capture();
        let thread = next.switch_runtime(previous_conversation, change)?;
        let model = recipe.model.map(|value| value.to_vec());
        let effort = recipe.effort.map(|value| value.to_vec());
        let (legacy, resume) = match recipe.legacy {
            Some(binding) => {
                let field = binding.field.to_vec();
                let wire = legacy_options::rebind(
                    runtime.launch().provider(&field),
                    Rebind {
                        model: model.clone(),
                        effort: effort.clone(),
                        effort_field: recipe.effort_field.map(|value| value.to_vec()),
                        thread,
                        thread_key: binding.thread_key.into(),
                    },
                )
                .map_err(|_| invalid())?;
                (Some((field, wire.into())), None)
            }
            None => (None, thread),
        };
        Ok(Self {
            conversation: next,
            mode: recipe.mode.to_vec(),
            accepts_prompts: recipe.accepts_prompts,
            subscription,
            model,
            effort,
            resume,
            legacy,
            remove_env: runtime
                .launch()
                .custom_model()
                .map_or_else(Vec::new, |model| model.environment_keys().to_vec()),
            environment: recipe.environment,
        })
    }

    pub(super) fn commit(
        self,
        runtime: &mut Runtime,
        environment: &mut OfficeSessionEnvironment,
        conversation: &mut OfficeSessionConversation,
    ) {
        runtime.select(self.mode, self.accepts_prompts);
        environment.replace_account(self.remove_env, self.environment);
        let launch = runtime.launch_mut();
        launch.set_custom_model(None);
        launch.set_subscription(self.subscription);
        launch.set_text(LaunchText::Model, self.model);
        launch.set_text(LaunchText::Effort, self.effort);
        if let Some((field, wire)) = self.legacy {
            launch.set_provider(field, Some(wire));
        }
        runtime.set_resume_id(self.resume);
        *conversation = self.conversation;
    }
}

fn conversation_change(
    before: &RuntimeSnapshot,
    recipe: &OfficeRuntimeRecipe,
) -> Result<RuntimeSwitch> {
    let previous = recipe
        .previous_legacy_field
        .as_ref()
        .and_then(|field| before.launch().provider(field));
    let departure =
        legacy_options::departure(previous, before.resume_id()).map_err(|_| invalid())?;
    let (configured_thread, allow_observed_alias) = match departure {
        Departure::Configured(thread) => (Some(thread), false),
        Departure::ObservedAlias => (None, true),
        Departure::LegacyValueWithoutThread => (None, false),
    };
    Ok(RuntimeSwitch {
        session_id: recipe.session_id.to_vec(),
        from: RuntimeScope::new(before.mode().to_vec(), &before.launch().source_key()),
        to: RuntimeScope::new(recipe.mode.to_vec(), &recipe.source),
        configured_thread,
        allow_observed_alias,
    })
}

fn invalid() -> Error {
    Error::from_reason("Invalid provider launch options")
}
