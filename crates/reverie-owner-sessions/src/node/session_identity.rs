//! The console object exposes the same native session that the registry receives.
use super::session_usage::OfficeSessionUsage;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::creation::IdentityCreation;
use reverie_core::live_sessions::{SessionIdentity, SessionOrigin};
use std::rc::Rc;

#[napi(object, object_to_js = false)]
pub struct OfficeSessionOrigin {
    pub id: Utf16String,
    pub working_dir: Option<Utf16String>,
    pub remote: bool,
    pub docker_hooks: Option<bool>,
    pub worker_attach_only: bool,
    pub history_limit: f64,
    pub created_at: f64,
    pub parent_session_id: Option<Utf16String>,
    pub owner: Option<Utf16String>,
}

#[napi]
pub struct OfficeSessionIdentity(Rc<SessionIdentity>);

impl OfficeSessionIdentity {
    pub(super) fn from_shared(identity: Rc<SessionIdentity>) -> Self {
        Self(identity)
    }
}

impl From<OfficeSessionOrigin> for IdentityCreation {
    fn from(config: OfficeSessionOrigin) -> Self {
        Self {
            id: config.id.to_vec(),
            owner: config.owner.map(|owner| owner.to_vec()),
            origin: SessionOrigin {
                working_dir: config.working_dir.map(|s| s.to_vec()),
                remote: config.remote,
                docker_hooks: config.docker_hooks,
                worker_attach_only: config.worker_attach_only,
                history_limit: config.history_limit,
                created_at: config.created_at,
                parent_session_id: config.parent_session_id.map(|s| s.to_vec()),
            },
        }
    }
}

/// The registry can retain this binding without exposing mutable counters or
/// the authority to assign a different owner through the JS projection.
#[napi]
pub struct OfficeSessionSource(Rc<SessionIdentity>);

impl OfficeSessionSource {
    pub(super) fn shared(&self) -> Rc<SessionIdentity> {
        Rc::clone(&self.0)
    }
}

#[napi]
impl OfficeSessionIdentity {
    #[napi(constructor)]
    pub fn new(config: OfficeSessionOrigin, usage: Option<&OfficeSessionUsage>) -> Self {
        Self::from_shared(
            IdentityCreation::from(config)
                .create(usage.map(OfficeSessionUsage::shared).unwrap_or_default()),
        )
    }

    #[napi]
    pub fn source(&self) -> OfficeSessionSource {
        OfficeSessionSource(Rc::clone(&self.0))
    }

    #[napi(getter)]
    pub fn id(&self) -> Utf16String {
        self.0.id().to_vec().into()
    }

    #[napi(getter)]
    pub fn working_dir(&self) -> Utf16String {
        self.0
            .origin()
            .working_dir
            .clone()
            .unwrap_or_default()
            .into()
    }

    #[napi(getter)]
    pub fn worker_attach_only(&self) -> bool {
        self.0.origin().worker_attach_only
    }

    #[napi(getter)]
    pub fn history_limit(&self) -> f64 {
        self.0.origin().history_limit
    }

    #[napi(getter)]
    pub fn created_at(&self) -> f64 {
        self.0.origin().created_at
    }

    #[napi(getter)]
    pub fn parent_session_id(&self) -> Option<Utf16String> {
        self.0.origin().parent_session_id.clone().map(Into::into)
    }

    #[napi(getter)]
    pub fn owner(&self) -> Option<Utf16String> {
        self.0.owner().map(Into::into)
    }

    #[napi]
    pub fn assign_owner(&self, username: Option<Utf16String>) {
        self.0.set_owner(username.map(|name| name.to_vec()));
    }

    #[napi(getter)]
    pub fn parent_agent_id(&self) -> Option<Utf16String> {
        self.0.parent_agent().map(Into::into)
    }

    #[napi]
    pub fn assign_parent_agent(&self, id: Option<Utf16String>) {
        self.0.set_parent_agent(id.map(|id| id.to_vec()));
    }

    #[napi(getter)]
    pub fn child_agent_ids(&self) -> Vec<Utf16String> {
        self.0.child_agents().into_iter().map(Into::into).collect()
    }

    #[napi]
    pub fn add_child(&self, id: Utf16String) {
        self.0.add_child(id.to_vec());
    }

    #[napi]
    pub fn remove_child(&self, id: Utf16String) {
        self.0.remove_child(&id);
    }
}
