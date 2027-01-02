//! Prepare all replacement values before the single runtime commit.
use super::RuntimeChangeError;
use crate::office_sessions::conversation::ConversationOwner;
use reverie_contracts::session_runtime_api::legacy_options::{self, Departure, Rebind, ThreadKey};
use reverie_core::{
    session_environment::{EnvEntry, SessionEnvironment},
    session_terminal::{
        conversation::{RuntimeScope, RuntimeSwitch},
        runtime::{
            Runtime, RuntimeSnapshot,
            launch::{
                LaunchText,
                source::{LocalModel, RecipeSource, Subscription},
            },
        },
    },
};
use reverie_store::office_sessions::launch_source;
use std::sync::Arc;

pub struct RecipeRequest {
    pub session_id: Vec<u16>,
    pub mode: Vec<u16>,
    pub accepts_prompts: bool,
    pub source: Vec<u16>,
    pub previous_legacy_field: Option<Vec<u16>>,
    pub legacy: Option<LegacyRecipe>,
    pub subscription: Option<String>,
    pub custom_model: Option<String>,
    pub model: Option<Vec<u16>>,
    pub effort: Option<Vec<u16>>,
    pub effort_field: Option<Vec<u16>>,
    pub environment: Vec<EnvEntry>,
}

pub struct LegacyRecipe {
    pub field: Vec<u16>,
    pub thread_key: ThreadKey,
}

pub(super) struct PreparedRecipe {
    conversation: ConversationOwner,
    mode: Vec<u16>,
    accepts_prompts: bool,
    source: RecipeSource,
    model: Option<Vec<u16>>,
    effort: Option<Vec<u16>>,
    resume: Option<Vec<u16>>,
    legacy: Option<(Vec<u16>, Arc<str>)>,
    environment: Vec<EnvEntry>,
}

impl PreparedRecipe {
    pub(super) fn prepare(
        runtime: &Runtime,
        before: &RuntimeSnapshot,
        previous: &ConversationOwner,
        conversation: &ConversationOwner,
        recipe: RecipeRequest,
    ) -> Result<Self, RuntimeChangeError> {
        let change = conversation_change(before, &recipe)?;
        let source = RecipeSource::select(
            &recipe.source,
            recipe.subscription.map(decode_subscription).transpose()?,
            recipe.custom_model.map(decode_local_model).transpose()?,
        )
        .ok_or(RuntimeChangeError::InvalidOptions)?;
        let mut next = conversation.clone();
        let thread = next
            .switch_runtime(previous, change)
            .map_err(|_| RuntimeChangeError::WrongConversation)?;
        let (legacy, resume) = match recipe.legacy {
            Some(binding) => {
                let field = binding.field;
                let wire = legacy_options::rebind(
                    runtime.launch().provider(&field),
                    Rebind {
                        model: recipe.model.clone(),
                        effort: recipe.effort.clone(),
                        effort_field: recipe.effort_field,
                        thread,
                        thread_key: binding.thread_key,
                    },
                )
                .map_err(|_| RuntimeChangeError::InvalidOptions)?;
                (Some((field, wire.into())), None)
            }
            None => (None, thread),
        };
        Ok(Self {
            conversation: next,
            mode: recipe.mode,
            accepts_prompts: recipe.accepts_prompts,
            source,
            model: recipe.model,
            effort: recipe.effort,
            resume,
            legacy,
            environment: recipe.environment,
        })
    }

    pub(super) fn commit(
        self,
        runtime: &mut Runtime,
        environment: &mut SessionEnvironment,
        conversation: &mut ConversationOwner,
    ) {
        runtime.select(self.mode, self.accepts_prompts);
        let launch = runtime.launch_mut();
        launch.replace_source(environment, self.source, self.environment);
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
    recipe: &RecipeRequest,
) -> Result<RuntimeSwitch, RuntimeChangeError> {
    let previous = recipe
        .previous_legacy_field
        .as_ref()
        .and_then(|field| before.launch().provider(field));
    let departure = legacy_options::departure(previous, before.resume_id())
        .map_err(|_| RuntimeChangeError::InvalidOptions)?;
    let (configured_thread, allow_observed_alias) = match departure {
        Departure::Configured(thread) => (Some(thread), false),
        Departure::ObservedAlias => (None, true),
        Departure::LegacyValueWithoutThread => (None, false),
    };
    Ok(RuntimeSwitch {
        session_id: recipe.session_id.clone(),
        from: RuntimeScope::new(before.mode().to_vec(), &before.launch().source_key()),
        to: RuntimeScope::new(recipe.mode.clone(), &recipe.source),
        configured_thread,
        allow_observed_alias,
    })
}

pub fn decode_local_model(json: String) -> Result<LocalModel, RuntimeChangeError> {
    launch_source::local_model(json).ok_or(RuntimeChangeError::InvalidOptions)
}

pub fn decode_subscription(json: String) -> Result<Subscription, RuntimeChangeError> {
    launch_source::subscription(json).ok_or(RuntimeChangeError::InvalidOptions)
}
