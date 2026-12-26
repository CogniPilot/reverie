//! Node transport for an internal session creation claim.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::runtime_flights::creation::{CreationAdmission, CreationEvidence, CreationKind};

#[napi]
pub struct OfficeCreationAdmission(CreationAdmission);

#[napi(object, object_to_js = false)]
pub struct OfficeCreationEvidence {
    pub method: String,
    pub url: String,
    pub route: String,
    pub owner: Option<Utf16String>,
    pub payload_matches: bool,
    pub same_request: bool,
}

impl OfficeCreationEvidence {
    fn view(&self) -> CreationEvidence<'_> {
        CreationEvidence {
            method: &self.method,
            url: &self.url,
            route: &self.route,
            owner: self.owner.as_deref(),
            payload_matches: self.payload_matches,
            same_request: self.same_request,
        }
    }
}

#[napi]
impl OfficeCreationAdmission {
    #[napi(constructor)]
    pub fn new(deferred: bool, owner: Option<Utf16String>) -> Self {
        let kind = if deferred {
            CreationKind::DeferredQuickStart
        } else {
            CreationKind::Session
        };
        Self(CreationAdmission::new(kind, owner.map(|id| id.to_vec())))
    }

    #[napi(getter)]
    pub fn deferred(&self) -> bool {
        self.0.deferred()
    }

    #[napi]
    pub fn claim(&mut self, evidence: OfficeCreationEvidence) -> bool {
        self.0.claim(&evidence.view())
    }

    #[napi]
    pub fn current(&self, evidence: OfficeCreationEvidence) -> bool {
        self.0.current(&evidence.view())
    }

    #[napi]
    pub fn close(&mut self) {
        self.0.close();
    }
}
