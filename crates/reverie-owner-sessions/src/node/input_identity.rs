//! Translate live Node observations to the Rust session input authority.
use super::terminal_registry::OfficeMuxRegistration;
use napi::bindgen_prelude::{ClassInstance, Utf16String};
use napi_derive::napi;
use reverie_core::session_terminal::input::{InputIdentity, InputObject, InputPane, InputProtocol};

#[napi]
#[derive(Default)]
pub struct OfficeInputObject {
    pub(super) identity: InputObject,
}

#[napi]
impl OfficeInputObject {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }
}

#[napi(object)]
pub struct OfficeInputProtocol {
    pub requires_empty_composer: bool,
    pub shell_key_guard: bool,
    pub key_burst_max_chars: Option<u32>,
}

impl From<OfficeInputProtocol> for InputProtocol {
    fn from(input: OfficeInputProtocol) -> Self {
        Self {
            requires_empty_composer: input.requires_empty_composer,
            shell_key_guard: input.shell_key_guard,
            key_burst_max_chars: input.key_burst_max_chars,
        }
    }
}

#[napi(object)]
pub struct OfficeInputPane<'env> {
    pub row: ClassInstance<'env, OfficeInputObject>,
    pub registration: Option<ClassInstance<'env, OfficeMuxRegistration>>,
    pub session_id: Option<Utf16String>,
    pub mux_name: Option<Utf16String>,
    pub pid: Option<f64>,
    pub owner: Option<Utf16String>,
}

impl From<OfficeInputPane<'_>> for InputPane {
    fn from(pane: OfficeInputPane<'_>) -> Self {
        Self {
            row: pane.row.identity.clone(),
            registration: pane.registration.map(|entry| entry.registration.clone()),
            session_id: pane.session_id.as_deref().map(<[u16]>::to_vec),
            mux_name: pane.mux_name.as_deref().map(<[u16]>::to_vec),
            pid: pane.pid,
            owner: pane.owner.as_deref().map(<[u16]>::to_vec),
        }
    }
}

#[napi(object)]
pub struct OfficeInputIdentity<'env> {
    pub workspace_epoch: f64,
    pub mode: Utf16String,
    pub owner: Option<Utf16String>,
    pub protocol: OfficeInputProtocol,
    pub mux: Option<ClassInstance<'env, OfficeInputObject>>,
    pub pane: Option<OfficeInputPane<'env>>,
    pub pty: Option<ClassInstance<'env, OfficeInputObject>>,
    pub registered: bool,
}

impl OfficeInputIdentity<'_> {
    pub(super) fn into_identity(self) -> Option<InputIdentity> {
        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
        if self.workspace_epoch.fract() != 0.0
            || !(0.0..=MAX_SAFE_INTEGER).contains(&self.workspace_epoch)
        {
            return None;
        }
        Some(InputIdentity {
            workspace_epoch: self.workspace_epoch as u64,
            mode: self.mode.to_vec(),
            owner: self.owner.as_deref().map(<[u16]>::to_vec),
            protocol: self.protocol.into(),
            mux: self.mux.map(|object| object.identity.clone()),
            pane: self.pane.map(InputPane::from),
            pty: self.pty.map(|object| object.identity.clone()),
            registered: self.registered,
        })
    }
}
