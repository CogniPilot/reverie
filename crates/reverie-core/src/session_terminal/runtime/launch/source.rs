//! Selected launch source and its unchanged persisted projection.
use std::sync::Arc;

#[derive(Clone)]
pub struct Subscription {
    document: Arc<str>,
    id: Option<Vec<u16>>,
    provider: Option<Vec<u16>>,
}

impl Subscription {
    pub fn provider(&self) -> Option<&[u16]> {
        self.provider.as_deref()
    }

    pub fn new(document: Arc<str>, id: Option<Vec<u16>>, provider: Option<Vec<u16>>) -> Self {
        Self {
            document,
            id,
            provider,
        }
    }

    pub fn document(&self) -> &str {
        &self.document
    }
}

#[derive(Clone)]
pub struct LocalModel {
    document: Arc<str>,
    endpoint: Option<Vec<u16>>,
    environment_keys: Vec<Vec<u16>>,
    config_dir: Option<Vec<u16>>,
    launch_model: Option<Vec<u16>>,
}

impl LocalModel {
    pub fn new(
        document: Arc<str>,
        endpoint: Option<Vec<u16>>,
        environment_keys: Vec<Vec<u16>>,
        config_dir: Option<Vec<u16>>,
        launch_model: Option<Vec<u16>>,
    ) -> Self {
        Self {
            document,
            endpoint,
            environment_keys,
            config_dir,
            launch_model,
        }
    }

    pub fn document(&self) -> &str {
        &self.document
    }

    pub fn environment_keys(&self) -> &[Vec<u16>] {
        &self.environment_keys
    }

    pub fn config_dir(&self) -> Option<&[u16]> {
        self.config_dir.as_deref()
    }

    pub fn launch_model(&self) -> Option<&[u16]> {
        self.launch_model.as_deref()
    }
}

const LOCAL: &str = "local:";

/// A replacement must bind the conversation to the source that will actually launch.
/// A standalone CLI may have its own opaque thread key without a saved account.
pub enum RecipeSource {
    Account(Option<Subscription>),
    Local(LocalModel),
}

impl RecipeSource {
    pub fn select(
        requested: &[u16],
        subscription: Option<Subscription>,
        model: Option<LocalModel>,
    ) -> Option<Self> {
        let local = requested
            .iter()
            .take(LOCAL.len())
            .copied()
            .eq(LOCAL.encode_utf16());
        match (subscription, model) {
            (None, Some(model)) if local && key(Some(&model), None) == requested => {
                Some(Self::Local(model))
            }
            (Some(account), None) if key(None, Some(&account)) == requested => {
                Some(Self::Account(Some(account)))
            }
            (None, None) if !local => Some(Self::Account(None)),
            _ => None,
        }
    }
}

pub(super) fn key(local: Option<&LocalModel>, subscription: Option<&Subscription>) -> Vec<u16> {
    let endpoint = local.and_then(|model| model.endpoint.as_deref());
    let (prefix, suffix) = match endpoint {
        Some(endpoint) => (LOCAL, endpoint),
        None => (
            "subscription:",
            subscription
                .and_then(|source| source.id.as_deref())
                .unwrap_or_default(),
        ),
    };
    prefix
        .encode_utf16()
        .chain(suffix.iter().copied())
        .collect()
}

pub(super) fn same_subscription(left: Option<&Subscription>, right: Option<&Subscription>) -> bool {
    left.and_then(|source| source.id.as_ref()) == right.and_then(|source| source.id.as_ref())
        && left.and_then(|source| source.provider.as_ref())
            == right.and_then(|source| source.provider.as_ref())
}
