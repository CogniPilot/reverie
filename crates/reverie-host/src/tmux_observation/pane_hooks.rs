//! Observe the launch environment bracketed by the exact local pane identity.
use super::{DIAGNOSTIC_BYTES, RegisteredPane, registered_live_pane, run};
use reverie_contracts::terminal_api::ProviderHookBinding;
use reverie_core::provider_hooks::Generation;

pub struct ProviderHookWitness {
    pane: RegisteredPane,
    binding: ProviderHookBinding,
    generation: Generation,
}

impl ProviderHookWitness {
    pub fn pane(&self) -> &RegisteredPane {
        &self.pane
    }

    pub fn binding(&self) -> &ProviderHookBinding {
        &self.binding
    }

    pub fn matches_generation(&self, raw: &str) -> bool {
        self.generation.matches(raw)
    }
}

/// The provider hook generation the launch environment of the live pane `pid` of session `name`
/// on `socket` holds, bracketed by two reads of that pane.
pub async fn observe_provider_hooks(
    socket: &str,
    name: &str,
    pid: i32,
) -> Option<ProviderHookWitness> {
    let pane = registered_live_pane(socket, name, pid).await?;
    let target = format!("={name}");
    let args = ["show-environment", "-t", &target, "REVERIE_HOOK_GENERATION"];
    let output = run(socket, &args, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES)
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = std::str::from_utf8(&output.bytes)
        .ok()?
        .strip_prefix("REVERIE_HOOK_GENERATION=")?
        .strip_suffix('\n')?;
    let generation = Generation::parse(value.to_owned())?;
    if registered_live_pane(socket, name, pid).await.as_ref() != Some(&pane) {
        return None;
    }
    let binding =
        ProviderHookBinding::from_observation(&pane.receipt_subject(), generation.as_str());
    Some(ProviderHookWitness {
        pane,
        binding,
        generation,
    })
}
