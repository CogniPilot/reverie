//! Retain per-account quota observations and share one refresh per account.
mod cache;
mod refresh;

use cache::{Cache, Credential, Query};
pub use refresh::Batch;
use reverie_contracts::{
    plan_install_receipt::{Provider, account_status::cli::LoginState},
    provider_usage::Usage,
};
use reverie_host::{claude_usage, codex_usage, plan_destination};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub(crate) status: Status,
    pub(crate) auth_state: &'static str,
    pub(crate) updated_at: u64,
    pub(crate) usage: Option<Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) usage_error: Option<&'static str>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    id: String,
    provider: Provider,
    config_dir: PathBuf,
}

impl Selection {
    pub fn new(id: String, provider: Provider, config_dir: PathBuf) -> Self {
        Self {
            id,
            provider,
            config_dir,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Status {
    Ready,
    SignedOut,
    Unavailable,
}

impl Status {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::SignedOut => "signed-out",
            Self::Unavailable => "unavailable",
        }
    }
}

impl Reading {
    fn signed_out() -> Self {
        Self {
            status: Status::SignedOut,
            auth_state: "signed-out",
            updated_at: now_ms(),
            usage: None,
            usage_error: None,
        }
    }
}

#[derive(Debug)]
pub struct Unavailable;

#[derive(Clone)]
pub struct Reader {
    version: Arc<str>,
    cache: Arc<Cache>,
}

impl Reader {
    pub fn new(version: String) -> Self {
        Self {
            version: version.into(),
            cache: Arc::new(Cache::default()),
        }
    }

    pub async fn read(
        &self,
        profile: Selection,
        codex_binary: Option<PathBuf>,
        cached: bool,
    ) -> Result<Arc<Reading>, Unavailable> {
        self.cache
            .read(
                Query {
                    profile,
                    codex_binary,
                    version: self.version.clone(),
                },
                cached,
            )
            .await
    }
}

async fn collect(query: &Query, credential: &Credential) -> Reading {
    let updated_at = now_ms();
    let profile = &query.profile;
    let binary = query
        .codex_binary
        .as_deref()
        .filter(|_| profile.provider == Provider::Openai);
    let auth = plan_destination::read_profile(profile.provider, &profile.config_dir, binary).await;
    let (usage, usage_error) = collect_limits(query, credential, auth).await;
    let status = match (credential, auth, usage.is_some()) {
        (Credential::Missing, _, _) => Status::SignedOut,
        (Credential::Present { .. }, LoginState::SignedOut, false)
            if profile.provider == Provider::Anthropic =>
        {
            Status::SignedOut
        }
        (_, _, true) => Status::Ready,
        _ => Status::Unavailable,
    };
    Reading {
        status,
        auth_state: auth.as_str(),
        updated_at,
        usage,
        usage_error,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}

async fn collect_limits(
    query: &Query,
    credential: &Credential,
    auth: LoginState,
) -> (Option<Usage>, Option<&'static str>) {
    if !matches!(credential, Credential::Present { .. }) {
        return (None, None);
    }
    let profile = &query.profile;
    match profile.provider {
        Provider::Openai => {
            let Some(binary) = query.codex_binary.as_deref() else {
                return (None, None);
            };
            (
                codex_usage::read(binary, &query.version, Some(&profile.config_dir)).await,
                None,
            )
        }
        Provider::Anthropic if auth == LoginState::SignedIn => {
            let observed = claude_usage::read(&profile.config_dir).await;
            (observed.usage, observed.usage_error)
        }
        Provider::Anthropic => (None, None),
    }
}
