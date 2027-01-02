//! Construct the original session graph once, before any transport publishes its views.
#[cfg(test)]
mod tests;
use super::{
    controls::{SessionConfiguration, SessionControls},
    conversation::ConversationOwner,
    runtime::RuntimeOwner,
};
use reverie_contracts::terminal_lane_v1::session_graph::InitialLaunchSettings;
use reverie_core::{
    live_sessions::{RegisteredUsage, SessionIdentity, SessionOrigin},
    session_environment::SessionEnvironment,
    session_tab::SessionTab,
    session_terminal::{
        conversation::{LaunchAliases, SavedThread},
        runtime::PriorityUpdate,
    },
};
use std::{cell::RefCell, rc::Rc};

pub struct IdentityCreation {
    pub id: Vec<u16>,
    pub origin: SessionOrigin,
    pub owner: Option<Vec<u16>>,
}

impl IdentityCreation {
    pub fn create(self) -> (Rc<SessionIdentity>, RegisteredUsage) {
        let usage = RegisteredUsage::default();
        let identity = SessionIdentity::new(self.id, self.origin, self.owner, Rc::clone(&usage));
        (identity, usage)
    }
}

pub struct RuntimeCreation {
    pub mode: Vec<u16>,
    pub accepts_prompts: bool,
    pub resume_id: Option<Vec<u16>>,
    pub priority: Option<PriorityUpdate>,
}

impl RuntimeCreation {
    pub fn create(self) -> RuntimeOwner {
        RuntimeOwner::new(
            self.mode,
            self.accepts_prompts,
            self.resume_id,
            self.priority,
        )
    }
}

pub struct TabCreation {
    pub name: Vec<u16>,
    pub source: Option<String>,
}

impl TabCreation {
    pub fn create(self) -> Rc<RefCell<SessionTab>> {
        Rc::new(RefCell::new(SessionTab::new(self.name, self.source)))
    }
}

pub struct ConversationCreation {
    pub omp_resume: Option<Vec<u16>>,
    pub codex_resume: Option<Vec<u16>>,
    pub configured_resume: Option<Vec<u16>>,
    pub chain: Vec<Vec<u16>>,
    pub pending: bool,
    pub threads: Vec<(Vec<u16>, SavedThread)>,
}

impl ConversationCreation {
    fn create(self, id: Vec<u16>, explicit_resume: Option<Vec<u16>>) -> ConversationOwner {
        ConversationOwner::new(
            LaunchAliases {
                session_id: id,
                explicit_resume,
                omp_resume: self.omp_resume,
                codex_resume: self.codex_resume,
                configured_resume: self.configured_resume,
            },
            self.chain,
            self.pending,
            self.threads,
        )
    }
}

pub struct SessionCreation {
    pub launch: InitialLaunchSettings,
    pub identity: IdentityCreation,
    pub runtime: RuntimeCreation,
    pub placement: SessionConfiguration,
    pub tab: TabCreation,
    pub conversation: ConversationCreation,
}

/// Transport views retain these original objects; none is rebuilt from a snapshot.
pub struct SessionParts {
    pub identity: Rc<SessionIdentity>,
    pub usage: RegisteredUsage,
    pub runtime: RuntimeOwner,
    pub controls: SessionControls,
    pub tab: Rc<RefCell<SessionTab>>,
    pub environment: SessionEnvironment,
    pub conversation: ConversationOwner,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CreationError {
    InconsistentPlacement,
    InvalidLaunch,
    InvalidContent,
    LaunchChanged,
}

impl CreationError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::InconsistentPlacement => "Session placement does not match its original source",
            Self::InvalidLaunch => "Invalid provider launch options",
            Self::InvalidContent => "CLI config must be a JSON object",
            Self::LaunchChanged => "Original launch initialization changed",
        }
    }
}

impl SessionCreation {
    pub fn create(self) -> Result<SessionParts, CreationError> {
        if self.identity.origin.remote != self.placement.remote {
            return Err(CreationError::InconsistentPlacement);
        }
        let explicit_resume = self.runtime.resume_id.clone();
        let (identity, usage) = self.identity.create();
        let (runtime, environment) = self.runtime.create().initialize_launch(self.launch)?;
        let controls =
            SessionControls::bind(self.placement, Rc::clone(&identity), runtime.shared());
        let conversation = self
            .conversation
            .create(identity.id().to_vec(), explicit_resume);
        Ok(SessionParts {
            identity,
            usage,
            runtime,
            controls,
            tab: self.tab.create(),
            environment,
            conversation,
        })
    }
}
