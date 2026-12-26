//! Transport for the shared runtime request contracts.
use napi::bindgen_prelude::{Either, Utf16String};
use napi_derive::napi;
use reverie_contracts::session_runtime_api::{Recovery, RuntimeRequest, Source};

#[napi(object)]
pub struct OfficeRecoveryRequest {
    pub force_restart: Option<bool>,
    pub confirm_session_id: Option<Utf16String>,
}

#[napi(object)]
pub struct OfficeSubscriptionRuntimeSource {
    pub kind: String,
    pub profile_id: Utf16String,
}

#[napi(object)]
pub struct OfficeLocalRuntimeSource {
    pub kind: String,
    pub endpoint_id: Utf16String,
}

#[napi(object)]
pub struct OfficeRuntimeRequest {
    pub force_restart: Option<bool>,
    pub confirm_session_id: Option<Utf16String>,
    pub mode: Utf16String,
    pub source: Either<OfficeSubscriptionRuntimeSource, OfficeLocalRuntimeSource>,
    pub model: Option<Utf16String>,
    pub effort: Option<Utf16String>,
}

#[napi]
pub fn office_decode_recovery_request(body: String) -> Either<OfficeRecoveryRequest, String> {
    match Recovery::decode(&body) {
        Ok(input) => Either::A(OfficeRecoveryRequest {
            force_restart: input.force_restart,
            confirm_session_id: input.confirm_session_id.map(Into::into),
        }),
        Err(error) => Either::B(error.into()),
    }
}

#[napi]
pub fn office_decode_runtime_request(body: String) -> Either<OfficeRuntimeRequest, String> {
    match RuntimeRequest::decode(&body) {
        Ok(input) => Either::A(input.into()),
        Err(error) => Either::B(error.into()),
    }
}

impl From<RuntimeRequest> for OfficeRuntimeRequest {
    fn from(value: RuntimeRequest) -> Self {
        let source = match value.source {
            Source::Subscription(id) => Either::A(OfficeSubscriptionRuntimeSource {
                kind: "subscription".into(),
                profile_id: id.into(),
            }),
            Source::Local(id) => Either::B(OfficeLocalRuntimeSource {
                kind: "local".into(),
                endpoint_id: id.into(),
            }),
        };
        Self {
            force_restart: value.recovery.force_restart,
            confirm_session_id: value.recovery.confirm_session_id.map(Into::into),
            mode: value.mode.into(),
            source,
            model: value.model.map(Into::into),
            effort: value.effort.map(Into::into),
        }
    }
}
