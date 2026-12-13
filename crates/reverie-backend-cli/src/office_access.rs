//! Publish the Rust policy for the synchronous HTTP adapter.
use reverie_core::office_access::{
    AGENT_CHAT_PREFIX, Caller, OWNER_PAGE_TREE, PRIVATE_TREES, RouteGroup, RouteScope, STATUS_PAGE,
};
use serde_json::{Map, Value, json};
use std::{io, process::ExitCode};

fn manifest() -> Value {
    let groups = RouteGroup::ALL
        .into_iter()
        .map(|group| {
            (
                group.name().to_owned(),
                json!(group.keys().collect::<Vec<_>>()),
            )
        })
        .collect::<Map<_, _>>();
    let allowed = RouteScope::ALL
        .into_iter()
        .map(|scope| {
            let callers: Vec<_> = Caller::ALL
                .into_iter()
                .filter(|&caller| scope.permits(caller))
                .map(Caller::name)
                .collect();
            (scope.name().to_owned(), json!(callers))
        })
        .collect::<Map<_, _>>();
    json!({
        "version": 1,
        "groups": groups,
        "allowed": allowed,
        "paths": {
            "privateTrees": PRIVATE_TREES,
            "ownerPageTree": OWNER_PAGE_TREE,
            "agentChatPrefix": AGENT_CHAT_PREFIX,
            "statusPage": STATUS_PAGE,
        }
    })
}

pub(super) fn export() -> ExitCode {
    if serde_json::to_writer(io::stdout().lock(), &manifest()).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
