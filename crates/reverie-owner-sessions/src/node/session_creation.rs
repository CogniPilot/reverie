//! Create one application session graph and expose views of its original objects.
use super::{
    session_conversation::{OfficeRuntimeThread, OfficeSessionConversation, saved_threads},
    session_environment::OfficeSessionEnvironment,
    session_identity::{OfficeSessionIdentity, OfficeSessionOrigin},
    session_runtime::{
        OfficeSessionPriority, OfficeSessionRuntime, initialization::OfficeInitialLaunch,
    },
    session_tab::OfficeSessionTab,
    session_terminal::{OfficeSessionControls, OfficeSessionPlacement, controls_view},
    session_usage::OfficeSessionUsage,
};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_application::office_sessions::creation::{
    ConversationCreation, RuntimeCreation, SessionCreation, SessionParts, TabCreation,
};

#[napi(object, object_to_js = false)]
pub struct OfficeInitialRuntime {
    pub mode: Utf16String,
    pub accepts_prompts: bool,
    pub resume_id: Option<Utf16String>,
    pub priority: Option<OfficeSessionPriority>,
}

impl From<OfficeInitialRuntime> for RuntimeCreation {
    fn from(config: OfficeInitialRuntime) -> Self {
        Self {
            mode: config.mode.to_vec(),
            accepts_prompts: config.accepts_prompts,
            resume_id: config.resume_id.map(|id| id.to_vec()),
            priority: config.priority.map(Into::into),
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeInitialTab {
    pub name: Utf16String,
    pub source: Option<String>,
}

impl From<OfficeInitialTab> for TabCreation {
    fn from(config: OfficeInitialTab) -> Self {
        Self {
            name: config.name.to_vec(),
            source: config.source,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeInitialConversation {
    pub omp_resume: Option<Utf16String>,
    pub codex_resume: Option<Utf16String>,
    pub configured_resume: Option<Utf16String>,
    pub chain: Vec<Utf16String>,
    pub pending: bool,
    pub threads: Option<Vec<OfficeRuntimeThread>>,
}

impl From<OfficeInitialConversation> for ConversationCreation {
    fn from(config: OfficeInitialConversation) -> Self {
        Self {
            omp_resume: config.omp_resume.map(|id| id.to_vec()),
            codex_resume: config.codex_resume.map(|id| id.to_vec()),
            configured_resume: config.configured_resume.map(|id| id.to_vec()),
            chain: config.chain.into_iter().map(|id| id.to_vec()).collect(),
            pending: config.pending,
            threads: saved_threads(config.threads),
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeSessionCreation {
    pub launch: Option<OfficeInitialLaunch>,
    pub identity: OfficeSessionOrigin,
    pub runtime: OfficeInitialRuntime,
    pub placement: OfficeSessionPlacement,
    pub tab: OfficeInitialTab,
    pub conversation: OfficeInitialConversation,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSessionState {
    pub identity: OfficeSessionIdentity,
    pub usage: OfficeSessionUsage,
    pub runtime: OfficeSessionRuntime,
    pub controls: OfficeSessionControls,
    pub tab: OfficeSessionTab,
    pub environment: OfficeSessionEnvironment,
    pub conversation: OfficeSessionConversation,
}

#[napi]
pub fn office_create_session_graph(config: OfficeSessionCreation) -> Result<OfficeSessionState> {
    let SessionParts {
        identity,
        usage,
        runtime,
        controls,
        tab,
        environment,
        conversation,
    } = SessionCreation {
        launch: config.launch.map(Into::into).unwrap_or_default(),
        identity: config.identity.into(),
        runtime: config.runtime.into(),
        placement: config.placement.into(),
        tab: config.tab.into(),
        conversation: config.conversation.into(),
    }
    .create()
    .map_err(|error| Error::from_reason(error.message()))?;
    Ok(OfficeSessionState {
        identity: OfficeSessionIdentity::from_shared(identity),
        usage: OfficeSessionUsage::from_shared(usage),
        runtime: OfficeSessionRuntime::from_owner(runtime),
        controls: controls_view(controls),
        tab: OfficeSessionTab::from_shared(tab),
        environment: OfficeSessionEnvironment::from_state(environment),
        conversation: OfficeSessionConversation::from_owner(conversation),
    })
}
