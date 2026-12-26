//! Project the disk snapshot from a fresh public session view and private recipe.
use super::OfficeSessionTerminal;
use napi::{
    Error, Result,
    bindgen_prelude::{JsObjectValue, Object, Unknown},
};
use napi_derive::napi;
use reverie_core::session_terminal::provider::ProviderHoldKind;

#[napi(string_enum = "kebab-case")]
pub enum OfficeSessionSnapshotKind {
    Ordinary,
    StoppedEmployee,
}

#[napi(object, object_to_js = false)]
pub struct OfficeSessionPersistence<'env> {
    pub kind: OfficeSessionSnapshotKind,
    pub private_fields: Object<'env>,
    pub permissions: Object<'env>,
    pub plan_replacement: bool,
    pub anthropic_account: bool,
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn retain_permission_recipe(&mut self) {
        self.retain_permission_recipe = true;
    }

    #[napi]
    pub fn persisted_snapshot<'env>(
        &self,
        mut state: Object<'env>,
        facts: OfficeSessionPersistence<'env>,
    ) -> Result<Object<'env>> {
        copy_fields(
            &mut state,
            &facts.private_fields,
            &["__envOverrides", "__attachmentHistory", "__customModel"],
        )?;
        if facts.anthropic_account && (facts.plan_replacement || self.retain_permission_recipe) {
            copy_fields(
                &mut state,
                &facts.permissions,
                &["claudeMode", "allowedTools"],
            )?;
        }
        for field in [
            "dockerProviderViewCurrent",
            "providerDispatchHoldKind",
            "providerInputHeld",
            "providerPresence",
        ] {
            remove_field(&mut state, field)?;
        }
        if matches!(facts.kind, OfficeSessionSnapshotKind::StoppedEmployee)
            || self.terminal.provider_hold_kind() != Some(ProviderHoldKind::Intrinsic)
        {
            remove_field(&mut state, "providerDispatchHeld")?;
        }
        if self.terminal.unconfirmed_input_held() {
            state.set_named_property("terminalInputHeld", true)?;
        } else {
            remove_field(&mut state, "terminalInputHeld")?;
        }
        Ok(state)
    }
}

fn copy_fields<'env>(
    state: &mut Object<'env>,
    source: &Object<'env>,
    fields: &[&str],
) -> Result<()> {
    for field in fields {
        // An enumerable undefined key still counts as supplied to the saved-row writer.
        let value = source.get_named_property::<Unknown<'env>>(field)?;
        state.set_named_property(field, value)?;
    }
    Ok(())
}

fn remove_field(state: &mut Object<'_>, field: &str) -> Result<()> {
    if !state.delete_named_property(field)? {
        return Err(Error::from_reason(format!(
            "Could not remove live session field {field}"
        )));
    }
    Ok(())
}
