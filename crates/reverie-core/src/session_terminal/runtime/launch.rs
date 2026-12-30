//! Provider launch options retained with the runtime's selection and rollback receipt.
use crate::session_environment::{EnvEntry, SessionEnvironment};
use std::{collections::BTreeMap, sync::Arc};

pub mod source;
use source::{LocalModel, Subscription};

#[derive(Clone, Copy)]
pub enum LaunchText {
    Model,
    ClaudeMode,
    AllowedTools,
    Effort,
    AdvisorModel,
}

#[derive(Clone)]
pub struct LaunchSettings {
    text: [Option<Vec<u16>>; 5],
    providers: BTreeMap<Vec<u16>, Arc<str>>,
    custom_model: Option<LocalModel>,
    custom_model_revision: Arc<()>,
    subscription: Option<Subscription>,
}

pub struct CustomModelRevision(Arc<()>);

impl Default for LaunchSettings {
    fn default() -> Self {
        let mut text = std::array::from_fn(|_| None);
        text[LaunchText::ClaudeMode as usize] =
            Some("dangerously-skip-permissions".encode_utf16().collect());
        Self {
            text,
            providers: BTreeMap::new(),
            custom_model: None,
            custom_model_revision: Arc::new(()),
            subscription: None,
        }
    }
}

impl LaunchSettings {
    pub fn text(&self, field: LaunchText) -> Option<&[u16]> {
        self.text[field as usize].as_deref()
    }

    pub fn set_text(&mut self, field: LaunchText, value: Option<Vec<u16>>) {
        self.text[field as usize] = value;
    }

    pub fn provider(&self, field: &[u16]) -> Option<&str> {
        self.providers.get(field).map(AsRef::as_ref)
    }

    pub fn set_provider(&mut self, field: Vec<u16>, value: Option<Arc<str>>) {
        if let Some(value) = value {
            self.providers.insert(field, value);
        } else {
            self.providers.remove(&field);
        }
    }

    pub fn custom_model(&self) -> Option<&LocalModel> {
        self.custom_model.as_ref()
    }

    /// A live model change and recovery remove the same former environment
    /// keys and advance the same revision, including when clearing a model.
    pub fn replace_custom_model(
        &mut self,
        environment: &mut SessionEnvironment,
        value: Option<LocalModel>,
        assign: Vec<EnvEntry>,
    ) -> Option<LocalModel> {
        let previous = std::mem::replace(&mut self.custom_model, value);
        let keys = previous
            .as_ref()
            .map_or_else(Vec::new, |model| model.environment_keys().to_vec());
        environment.update(keys, assign);
        self.custom_model_revision = Arc::new(());
        previous
    }

    /// Replace endpoint bookkeeping and account overrides in one synchronous edit.
    pub fn replace_source(
        &mut self,
        environment: &mut SessionEnvironment,
        source: source::RecipeSource,
        assign: Vec<EnvEntry>,
    ) {
        let (model, subscription) = match source {
            source::RecipeSource::Account(account) => (None, account),
            source::RecipeSource::Local(model) => (Some(model), None),
        };
        self.replace_custom_model(environment, model, Vec::new());
        environment.select_account(assign);
        self.set_subscription(subscription);
    }

    pub fn custom_model_revision(&self) -> CustomModelRevision {
        CustomModelRevision(Arc::clone(&self.custom_model_revision))
    }

    pub fn custom_model_current(&self, revision: &CustomModelRevision) -> bool {
        Arc::ptr_eq(&self.custom_model_revision, &revision.0)
    }

    pub fn subscription(&self) -> Option<&str> {
        self.subscription.as_ref().map(Subscription::document)
    }

    pub fn set_subscription(&mut self, value: Option<Subscription>) {
        self.subscription = value;
    }

    pub fn source_key(&self) -> Vec<u16> {
        source::key(self.custom_model.as_ref(), self.subscription.as_ref())
    }

    pub(super) fn source_matches(&self, key: &[u16], subscription: Option<&Subscription>) -> bool {
        self.source_key() == key
            && source::same_subscription(self.subscription.as_ref(), subscription)
    }
}
