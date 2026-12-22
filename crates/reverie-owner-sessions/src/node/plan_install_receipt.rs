//! Temporary paired-office adapter for the worker-client receipt contract.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_contracts::js_json::{Value, parse_unique};
use reverie_contracts::plan_install_receipt::{
    self, Mode, ReattachError, Receipt, RetainedInstallation, Scope, account_status, placement,
};
use reverie_core::plan_move::MAX_JOURNAL_BYTES;

const INVALID: &str = "DOCKER_PLAN_INSTALL_UNCONFIRMED";
const BINDING: &str = "DOCKER_PLAN_INSTALL_BINDING_CHANGED";
const REATTACH: &str = "DOCKER_CONTINUATION_REATTACH_IDENTITY_UNCONFIRMED";

#[napi]
pub fn office_plan_receipt_fields() -> Vec<&'static str> {
    plan_install_receipt::RECEIPT_FIELDS.to_vec()
}

#[napi]
pub fn office_verify_plan_protocol(wire: String) -> bool {
    plan_install_receipt::verify_protocol(&wire)
}

#[napi]
pub async fn office_verify_installed_plan_protocol(digest: String) -> bool {
    reverie_host::plan_protocol::verify_installed(digest).await
}

#[napi]
pub fn office_plan_account_status_arguments(selection: String) -> Result<Vec<String>> {
    account_status::engine_arguments(&selection)
        .ok_or_else(|| Error::from_reason("DOCKER_PLAN_ACCOUNT_TARGET_UNCONFIRMED"))
}

#[napi]
pub fn office_verify_plan_account_status(wire: String, provider: String) -> bool {
    account_status::Status::confirmed(&wire, &provider)
}

#[napi]
pub fn office_plan_generation_paths(selection: String) -> Result<String> {
    let refuse = || Error::from_reason("Docker plan generation unavailable");
    let paths = placement::generation_paths(&selection).ok_or_else(refuse)?;
    serde_json::to_string(&paths).map_err(|_| refuse())
}

#[napi]
pub fn office_plan_destination_environment(selection: String, inherited: String) -> Result<String> {
    placement::destination_environment(&selection, &inherited)
        .ok_or_else(|| Error::from_reason("Docker source environment unconfirmed"))
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanReceiptHome {
    pub dev: String,
    pub ino: String,
}

#[napi]
pub fn office_plan_receipt_scope(work: String) -> Result<String> {
    let refuse = || Error::from_reason(BINDING);
    if work.len() > MAX_JOURNAL_BYTES as usize {
        return Err(refuse());
    }
    let Value::Object(work) = parse_unique(&work, 128).map_err(|_| refuse())? else {
        return Err(refuse());
    };
    let scope = Scope::from_work(&work).ok_or_else(refuse)?;
    serde_json::to_string(&scope).map_err(|_| refuse())
}

#[napi]
pub fn office_read_plan_receipt(
    wire: String,
    live: bool,
    scope: Option<String>,
    home: Option<OfficePlanReceiptHome>,
) -> Result<String> {
    let mode = if live { Mode::Live } else { Mode::Initial };
    let receipt = Receipt::read(&wire, mode).ok_or_else(|| Error::from_reason(INVALID))?;
    if let Some(scope) = scope {
        let scope: Scope = serde_json::from_str(&scope).map_err(|_| Error::from_reason(BINDING))?;
        if !receipt.matches_scope(&scope) {
            return Err(Error::from_reason(BINDING));
        }
    }
    if home.is_some_and(|home| !receipt.matches_home(&home.dev, &home.ino)) {
        return Err(Error::from_reason(BINDING));
    }
    serde_json::to_string(&receipt).map_err(|_| Error::from_reason(INVALID))
}

#[napi]
pub fn office_plan_receipt_matches_installation(initial: String, live: String) -> bool {
    Receipt::read(&initial, Mode::Initial)
        .zip(Receipt::read(&live, Mode::Live))
        .is_some_and(|(initial, live)| live.matches_installation(&initial))
}

#[napi(object, object_to_js = false)]
pub struct OfficeRetainedPlanReceipt {
    pub scope: String,
    pub home_dev: String,
    pub home_ino: String,
    pub original_device: String,
    pub result_digest: String,
    pub auth_digest: Option<String>,
}

#[napi]
pub fn office_reattached_plan_token(
    wire: String,
    expected: OfficeRetainedPlanReceipt,
) -> Result<String> {
    let scope = serde_json::from_str(&expected.scope).map_err(|_| Error::from_reason(REATTACH))?;
    RetainedInstallation {
        scope: &scope,
        home_dev: &expected.home_dev,
        home_ino: &expected.home_ino,
        original_device: &expected.original_device,
        result_digest: &expected.result_digest,
        auth_digest: expected.auth_digest.as_deref(),
    }
    .verify(&wire)
    .map_err(|error| {
        Error::from_reason(match error {
            ReattachError::Unconfirmed => REATTACH,
            ReattachError::AuthChanged => "DOCKER_PLAN_ACCOUNT_AUTH_CHANGED",
        })
    })
}

#[napi]
pub fn office_plan_source_context(wire: String, provider: Option<String>) -> Result<String> {
    let provider = provider
        .as_deref()
        .map(|name| {
            plan_install_receipt::Provider::parse(name)
                .ok_or_else(|| Error::from_reason("context-provider"))
        })
        .transpose()?;
    let context = plan_install_receipt::source_context::Context::read(&wire, provider)
        .map_err(Error::from_reason)?;
    serde_json::to_string(&context).map_err(|_| Error::from_reason("context-json"))
}

#[napi]
pub fn office_project_plan_material(selection: String, auth_digest: String) -> Result<String> {
    let projection = plan_install_receipt::material::project(&selection, auth_digest)
        .map_err(|error| Error::from_reason(error.phase()))?;
    serde_json::to_string(&projection).map_err(|_| Error::from_reason("material-json"))
}

#[napi]
pub fn office_encode_plan_payload(
    selection: String,
    container_id: String,
    auth: String,
    identity: String,
) -> Result<String> {
    plan_install_receipt::material::payload(&selection, container_id, auth, identity)
        .map_err(|_| Error::from_reason("Private native plan payload unconfirmed"))
}

#[napi]
pub fn office_plan_auth_digest(auth: String) -> String {
    plan_install_receipt::material::digest(auth.as_bytes())
}
