//! Saved session configuration for the original pane or a newly approved reboot launch.
use super::row::{self, MODE_CONFIGS, present};
use reverie_contracts::js_json::{Object, Value, truthy};

mod effects;
pub use effects::{
    RestoreCompletion, RestoreEffects, RestorePreparation, RestoredAutomation, RestoredMaintenance,
    RestoredResume,
};

const SHARED: &[&str] = &[
    "nameSource",
    "openCodeConfig",
    "subscriptionProfile",
    "runtimeThreads",
    "effort",
    "model",
    "advisorModel",
    "lastSubmitAt",
    "claudeSessionChain",
    "claudeSessionIdPending",
    "lastActivityAt",
    "parentSessionId",
];
const SURVIVING_PANE: &[&str] = &[
    "paneExit",
    "viewerInputHeld",
    "providerDispatchHeld",
    "terminalInputHeld",
    "displayModel",
    "promptCache",
];

/// Restore observations and configured overrides only for the original mux row.
/// The caller must still confirm that registration and resolve current owner grants.
pub fn surviving_pane(mux: &Object, saved: &Object, nested_resume: bool) -> Option<Object> {
    if mux.get("remote").is_some_and(truthy)
        || saved.get("remote").is_some_and(truthy)
        || row::retired_plan_source(saved)
    {
        return None;
    }
    let mut config = shared(saved);
    copy(&mut config, mux, &["workingDir", "mode"]);
    put(&mut config, "id", mux.get("sessionId"));
    put(&mut config, "discoveredMuxSession", mux.get("discovered"));
    put(&mut config, "envOverrides", saved.get("__envOverrides"));
    put(
        &mut config,
        "name",
        saved
            .get("name")
            .filter(|value| truthy(value))
            .or_else(|| mux.get("name").filter(|value| truthy(value)))
            .or_else(|| mux.get("muxName")),
    );
    put(
        &mut config,
        "createdAt",
        mux.get("createdAt")
            .filter(|value| truthy(value))
            .or_else(|| saved.get("createdAt")),
    );
    for field in ["owner", "docker"] {
        put(
            &mut config,
            field,
            present(mux, field).or_else(|| saved.get(field)),
        );
    }
    copy(&mut config, saved, SURVIVING_PANE);
    if nested_resume {
        put(&mut config, "codexConfig", saved.get("codexConfig"));
    }
    if let Some((_, field)) = MODE_CONFIGS
        .iter()
        .find(|(mode, _)| *mode != "codex" && row::is_text(mux, "mode", mode))
    {
        put(&mut config, field, saved.get(field));
    }
    Some(config)
}

/// Restore the old session's configuration for a new pane. The reboot protocol
/// selects the launch target and current owner authorization supplies overrides.
pub fn reboot(saved: &Object) -> Object {
    let mut config = shared(saved);
    copy(
        &mut config,
        saved,
        &["id", "workingDir", "mode", "name", "owner", "createdAt"],
    );
    config
}

fn shared(saved: &Object) -> Object {
    let mut config = Object::default();
    copy(&mut config, saved, SHARED);
    put(
        &mut config,
        "attachmentHistory",
        present(saved, "__attachmentHistory").or_else(|| saved.get("attachmentHistory")),
    );
    config
}

fn put(config: &mut Object, field: &str, value: Option<&Value>) {
    if let Some(value) = value {
        config.set(field, value.clone());
    }
}

fn copy(config: &mut Object, record: &Object, fields: &[&str]) {
    for field in fields {
        put(config, field, record.get(field));
    }
}

#[cfg(test)]
mod tests;
