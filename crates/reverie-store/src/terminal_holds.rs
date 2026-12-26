//! Cold recovery evidence from the same documents used by the installed Office.

use crate::{
    error::{Result, StoreError, StoreFault},
    mux_metadata::SavedPaneBinding,
    owner_stop::OwnerStopJournal,
    private_document::Document,
    private_fs::{Directory, Stamp, private_stamp},
};
use reverie_contracts::{
    js_json::{Object, Value},
    provider_launch::state_edit::read_session,
    terminal_api::ProviderHoldKind,
};
use std::path::Path;

const STATE: Document<'static> = Document {
    name: "state.json",
    lock: "state.json.lock",
    temporary: ".state-",
    bound: crate::main_state::MAX_BYTES,
    stamp: private_stamp,
};
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);

/// Denial evidence from saved state. A cleared hold supplies no live terminal authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedTerminalHolds {
    pub provider: Option<ProviderHoldKind>,
    pub terminal_input: bool,
    pub owner_stop_pending: bool,
    shell_recovery: bool,
    revision: Stamp,
    local: bool,
    owner: Option<Vec<u16>>,
    mode: Option<Vec<u16>>,
}

impl SavedTerminalHolds {
    pub fn read(root: &Path, id: &str) -> Result<Option<Self>> {
        let snapshot = STATE.read_from(Directory::open_owner_writable(root)?)?;
        let Some(bytes) = snapshot.existing() else {
            return Ok(None);
        };
        let state = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
        let id_units: Vec<_> = id.encode_utf16().collect();
        let Some(saved) = read_session(state, &id_units).map_err(|_| INVALID)? else {
            return Ok(None);
        };
        let session = saved.session;
        Ok(Some(Self {
            provider: provider_hold(&session, saved.launch_held),
            terminal_input: positive_flag(&session, "terminalInputHeld"),
            owner_stop_pending: OwnerStopJournal::new(root.join("owner-stops")).pending(id),
            shell_recovery: saved.local_shell_intent.is_some(),
            revision: snapshot.stamp().cloned().ok_or(INVALID)?,
            local: local_session(&session),
            owner: session_owner(&session)?,
            mode: session_string(&session, "mode")?,
        }))
    }

    pub fn admits_local_pane(&self, binding: &SavedPaneBinding) -> bool {
        self.local && !binding.remote && self.owner == binding.owner
    }

    pub fn mode(&self) -> Option<&[u16]> {
        self.mode.as_deref()
    }

    pub fn can_check_shell(&self) -> bool {
        self.shell_recovery
            && self.local
            && !self.owner_stop_pending
            && !self.terminal_input
            && self.provider == Some(ProviderHoldKind::LoadedIntent)
    }
}

fn local_session(session: &Object) -> bool {
    ["remote", "docker"]
        .into_iter()
        .all(|key| matches!(session.get(key), None | Some(Value::Null)))
        && !matches!(session.get("status"), Some(Value::String(status))
            if status.iter().copied().eq("stopped".encode_utf16()))
}

fn session_owner(session: &Object) -> Result<Option<Vec<u16>>> {
    session_string(session, "owner")
}

fn session_string(session: &Object, key: &str) -> Result<Option<Vec<u16>>> {
    match session.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(owner)) => Ok(Some(owner.clone())),
        _ => Err(INVALID),
    }
}

fn provider_hold(session: &Object, launch_held: bool) -> Option<ProviderHoldKind> {
    if positive_flag(session, "providerDispatchHeld") {
        return Some(ProviderHoldKind::Intrinsic);
    }
    launch_held.then_some(ProviderHoldKind::LoadedIntent)
}

fn positive_flag(session: &Object, key: &str) -> bool {
    session.get(key) == Some(&Value::Bool(true))
}
