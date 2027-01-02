//! Original session graphs and revocable runtime selections on the private owner lanes.
mod conversation;
mod creation;
mod environment;
mod tab;
mod usage;
use super::{Number, RequestId};
use crate::session_runtime_api::change::{AccountRefresh, RecipeRequest};
pub use conversation::{
    ConversationReply, ConversationRequest, Interactive, MuxResume, ResumeSource,
};
pub use creation::{
    Conversation, Creation, Identity, InitialLaunchSettings, InitialOverride, InitialProvider,
    Placement, Priority, Runtime, Tab, Thread,
};
pub use environment::{EnvironmentEntry, EnvironmentRead, EnvironmentReply, EnvironmentRequest};
use serde::{Deserialize, Serialize};
pub use tab::{TabRequest, TabSnapshot};
pub use usage::{UsageDelta, UsageReply, UsageRequest};

macro_rules! identity {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
        #[serde(transparent)]
        pub struct $name(RequestId);
        impl $name {
            pub fn try_new(value: u64) -> Option<Self> {
                RequestId::try_new(value).map(Self)
            }
            pub fn get(self) -> u64 {
                self.0.get()
            }
        }
    };
}
identity!(SessionHandle);
identity!(SelectionId);
identity!(EnvironmentId);
identity!(ChangeId);

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ChangeRequest {
    ReplaceRecipe { recipe: Box<RecipeRequest> },
    RefreshAccount { account: AccountRefresh },
    Rollback,
    Release,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Request {
    Create {
        handle: SessionHandle,
        config: Box<Creation>,
    },
    Read {
        handle: SessionHandle,
    },
    Release {
        handle: SessionHandle,
    },
    AssignOwner {
        handle: SessionHandle,
        owner: Option<Vec<u16>>,
    },
    SelectRuntime {
        handle: SessionHandle,
        mode: Vec<u16>,
        accepts_prompts: bool,
    },
    CaptureSelection {
        handle: SessionHandle,
    },
    BeginChange {
        handle: SessionHandle,
    },
    Change {
        handle: SessionHandle,
        id: ChangeId,
        request: ChangeRequest,
    },
    SelectionCurrent {
        handle: SessionHandle,
        selection: SelectionId,
    },
    ReleaseSelection {
        handle: SessionHandle,
        selection: SelectionId,
    },
    Tab {
        handle: SessionHandle,
        request: TabRequest,
    },
    Environment {
        handle: SessionHandle,
        request: EnvironmentRequest,
    },
    Conversation {
        handle: SessionHandle,
        request: ConversationRequest,
    },
    Usage {
        handle: SessionHandle,
        request: UsageRequest,
    },
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub id: Vec<u16>,
    pub owner: Option<Vec<u16>>,
    pub mode: Vec<u16>,
    pub accepts_prompts: bool,
    pub resume_id: Option<Vec<u16>>,
    pub version: Option<Vec<u16>>,
    pub priority: Priority,
    pub created_at: Number,
    pub history_limit: Number,
    pub parent_session_id: Option<Vec<u16>>,
    pub name: Vec<u16>,
    pub name_source: String,
    pub conversation: Option<Vec<u16>>,
    pub conversation_pending: bool,
    pub conversation_first_hand: bool,
    pub conversation_chain: Vec<Vec<u16>>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Reply {
    Created,
    Snapshot { value: Box<Snapshot> },
    Selection { id: SelectionId },
    Change { id: ChangeId },
    Failure { failure: String },
    Current { value: bool },
    Changed { value: bool },
    Tab { value: TabSnapshot },
    Environment { value: EnvironmentReply },
    Conversation { value: ConversationReply },
    Usage { value: UsageReply },
    Done,
}
