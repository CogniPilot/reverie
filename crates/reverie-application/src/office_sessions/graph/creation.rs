//! Decode transport values into the same application constructor used by local views.
use crate::office_sessions::{
    controls::SessionConfiguration,
    creation::{
        ConversationCreation, IdentityCreation, RuntimeCreation, SessionCreation, TabCreation,
    },
};
use reverie_contracts::terminal_lane_v1::session_graph as wire;
use reverie_core::{
    live_sessions::SessionOrigin,
    session_terminal::{conversation::SavedThread, runtime::PriorityUpdate},
};

impl From<wire::Creation> for SessionCreation {
    fn from(config: wire::Creation) -> Self {
        Self {
            launch: config.launch,
            identity: config.identity.into(),
            runtime: config.runtime.into(),
            placement: config.placement.into(),
            tab: config.tab.into(),
            conversation: config.conversation.into(),
        }
    }
}

impl From<wire::Identity> for IdentityCreation {
    fn from(config: wire::Identity) -> Self {
        Self {
            id: config.id,
            owner: config.owner,
            origin: SessionOrigin {
                working_dir: config.working_dir,
                remote: config.remote,
                docker_hooks: config.docker_hooks,
                worker_attach_only: config.worker_attach_only,
                history_limit: config.history_limit.value(),
                created_at: config.created_at.value(),
                parent_session_id: config.parent_session_id,
            },
        }
    }
}

impl From<wire::Runtime> for RuntimeCreation {
    fn from(config: wire::Runtime) -> Self {
        Self {
            mode: config.mode,
            accepts_prompts: config.accepts_prompts,
            resume_id: config.resume_id,
            priority: config.priority.map(|priority| PriorityUpdate {
                enabled: Some(priority.enabled),
                nice_value: Some(priority.nice_value.value()),
            }),
        }
    }
}

impl From<wire::Placement> for SessionConfiguration {
    fn from(config: wire::Placement) -> Self {
        Self {
            use_mux: config.use_mux,
            docker: config.docker,
            remote: config.remote,
            worker_socket: config
                .worker_socket
                .map(|units| String::from_utf16_lossy(&units)),
            resource_launch: config.resource_launch,
            remote_viewer: config.remote_viewer,
            discovered: config.discovered,
            docker_continuation: config.docker_continuation,
            restored_hold: config.restored_hold,
            restored_unconfirmed_input: config.restored_unconfirmed_input,
        }
    }
}

impl From<wire::Tab> for TabCreation {
    fn from(config: wire::Tab) -> Self {
        Self {
            name: config.name,
            source: config.source.map(|units| String::from_utf16_lossy(&units)),
        }
    }
}

impl From<wire::Conversation> for ConversationCreation {
    fn from(config: wire::Conversation) -> Self {
        Self {
            omp_resume: config.omp_resume,
            codex_resume: config.codex_resume,
            configured_resume: config.configured_resume,
            chain: config.chain,
            pending: config.pending,
            threads: config.threads.into_iter().map(thread).collect(),
        }
    }
}

fn thread(value: wire::Thread) -> (Vec<u16>, SavedThread) {
    match value {
        wire::Thread::Id { key, thread } => (key, SavedThread::Id(thread)),
        wire::Thread::LegacyJson { key, json } => (key, SavedThread::LegacyJson(json)),
    }
}
