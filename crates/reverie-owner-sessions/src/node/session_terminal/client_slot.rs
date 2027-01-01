//! A terminal owns the key for one physical client. Keep only the opaque key
//! here. A strong native reference to the actual client would root its event
//! listeners and, through them, the terminal itself.
use super::{
    OfficeConsolePty, OfficeSessionTerminal, OfficeTerminalClientKind,
    OfficeTerminalClientObservation,
};
use napi::{
    Error, Result,
    bindgen_prelude::{Env, Object, ObjectFinalize, ObjectRef},
};
use napi_derive::napi;
use reverie_core::session_terminal::{TerminalBinding, TerminalClientInstallation};

#[napi]
pub struct OfficeTerminalBinding(TerminalBinding);

pub(super) struct ClientSlot {
    key: ObjectRef,
    installation: TerminalClientInstallation,
}

impl ObjectFinalize for OfficeSessionTerminal {
    fn finalize(mut self, env: Env) -> Result<()> {
        let client = self.release_client(&env);
        if let Some(slot) = self.mux_slot.take() {
            slot.unref(&env)?;
        }
        client
    }
}

impl OfficeSessionTerminal {
    pub(super) fn release_client(&mut self, env: &Env) -> Result<()> {
        self.direct_exit = None;
        if let Some(slot) = self.client_slot.take() {
            slot.key.unref(env)?;
        }
        Ok(())
    }

    fn original_client<'a>(
        slot: &'a Option<ClientSlot>,
        env: &Env,
        key: Object<'_>,
    ) -> Result<&'a ClientSlot> {
        if let Some(slot) = slot
            && env.strict_equals(slot.key.get_value(env)?, key)?
        {
            return Ok(slot);
        }
        Err(Error::from_reason("The installed terminal client changed"))
    }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn capture_binding(&self) -> OfficeTerminalBinding {
        OfficeTerminalBinding(self.terminal.binding())
    }

    #[napi]
    pub fn binding_current(&self, original: &OfficeTerminalBinding) -> bool {
        self.terminal.bound(&original.0)
    }

    #[napi(getter)]
    pub fn client_slot<'env>(&self, env: &'env Env) -> Result<Option<Object<'env>>> {
        self.client_slot
            .as_ref()
            .map(|slot| slot.key.get_value(env))
            .transpose()
    }

    #[napi]
    pub fn stage_client<'env>(&mut self, env: &'env Env) -> Result<Object<'env>> {
        let key = Object::new(env)?;
        let previous = self.client_slot.replace(ClientSlot {
            key: key.create_ref()?,
            installation: self.terminal.stage_client(),
        });
        self.direct_exit = None;
        if let Some(previous) = previous {
            previous.key.unref(env)?;
        }
        Ok(key)
    }

    #[napi]
    pub fn reconnect_client<'env>(
        &mut self,
        env: &'env Env,
        key: Object<'env>,
    ) -> Result<Object<'env>> {
        let current = Self::original_client(&self.client_slot, env, key)?;
        if !self.terminal.can_rebind_interactive_client() {
            return current.key.get_value(env);
        }
        self.stage_client(env)
    }

    #[napi]
    pub fn bind_client(
        &mut self,
        env: &Env,
        kind: OfficeTerminalClientKind,
        key: Object<'_>,
        original: Option<&OfficeConsolePty>,
    ) -> Result<OfficeTerminalClientObservation> {
        let slot = Self::original_client(&self.client_slot, env, key)?;
        let observation = self
            .terminal
            .subscribe_client(&slot.installation, kind.into())
            .ok_or_else(|| Error::from_reason("The terminal client subscription expired"))?;
        self.direct_exit = original.and_then(OfficeConsolePty::direct_exit);
        Ok(OfficeTerminalClientObservation(observation))
    }

    #[napi]
    pub fn clear_client(&mut self, env: &Env, key: Object<'_>) -> Result<()> {
        Self::original_client(&self.client_slot, env, key)?;
        self.terminal.clear_client();
        self.release_client(env)
    }
}
