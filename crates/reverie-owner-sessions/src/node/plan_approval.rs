//! Transport for the controller's Rust plan approval custody.
use napi::{Error, Result, tokio::task::spawn_blocking};
use napi_derive::napi;
use reverie_contracts::{office_plan, plan_request_journal};
use reverie_host::plan_approval::{self, Failure};
use reverie_store::plan_requests::Journal;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[napi]
pub struct OfficePlanCapabilities(PathBuf);

#[napi]
impl OfficePlanCapabilities {
    #[napi(constructor)]
    pub fn new(root: String) -> Self {
        Self(root.into())
    }

    #[napi]
    pub async fn write(&self, wire: String) -> Result<String> {
        self.effect(move |root| {
            let path = plan_approval::write(root, wire.as_bytes()).map_err(refusal)?;
            path.into_os_string()
                .into_string()
                .map_err(|_| refusal(Failure::Unavailable))
        })
        .await
    }

    #[napi]
    pub async fn read(&self, session: String, request: String) -> Result<String> {
        self.effect(move |root| {
            let capability = plan_approval::read(root, &session, &request).map_err(refusal)?;
            serde_json::to_string(&capability).map_err(|_| refusal(Failure::Unavailable))
        })
        .await
    }

    #[napi]
    pub async fn remove(&self, session: String, request: String) -> Result<()> {
        self.effect(move |root| plan_approval::remove(root, &session, &request).map_err(refusal))
            .await
    }
}

impl OfficePlanCapabilities {
    async fn effect<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Path) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let root = self.0.clone();
        spawn_blocking(move || work(&root))
            .await
            .map_err(|_| refusal(Failure::Unavailable))?
    }
}

fn refusal(error: Failure) -> Error {
    Error::from_reason(error.message())
}

#[napi]
pub fn office_validate_plan_request(wire: String) -> Result<()> {
    plan_request_journal::record(&wire).map_err(|_| Error::from_reason("Invalid plan request"))
}

#[napi]
pub fn office_restore_plan_requests(wire: String) -> Result<String> {
    plan_request_journal::after_restart(&wire)
        .map_err(|_| Error::from_reason("Invalid plan approval journal"))
}

#[napi(object)]
pub struct OfficePlanApprovalNonce {
    pub nonce: String,
    pub nonce_hash: String,
}

#[napi]
pub fn office_issue_plan_approval_nonce() -> Result<OfficePlanApprovalNonce> {
    let nonce = plan_approval::new_nonce().map_err(refusal)?;
    let nonce_hash = office_plan::nonce_hash(&nonce).map_err(|_| refusal(Failure::Invalid))?;
    Ok(OfficePlanApprovalNonce { nonce, nonce_hash })
}

#[napi]
pub fn office_plan_approval_nonce_matches(expected: String, nonce: String) -> bool {
    office_plan::nonce_matches(&expected, &nonce)
}

#[napi]
pub struct OfficePlanRequestJournal(Arc<Journal>);

#[napi]
impl OfficePlanRequestJournal {
    #[napi(constructor)]
    pub fn new(path: String) -> Self {
        Self(Arc::new(Journal::new(path.into())))
    }

    #[napi]
    pub async fn load(&self) -> Result<String> {
        let journal = self.0.clone();
        spawn_blocking(move || {
            journal
                .load()
                .map_err(|error| Error::from_reason(error.code()))
        })
        .await
        .map_err(|_| Error::from_reason("Plan request journal unavailable"))?
    }

    #[napi]
    pub async fn save(&self, wire: String) -> Result<()> {
        let journal = self.0.clone();
        spawn_blocking(move || {
            journal
                .save(wire)
                .map_err(|error| Error::from_reason(error.code()))
        })
        .await
        .map_err(|_| Error::from_reason("Plan request journal unavailable"))?
    }
}
