//! The paired adapter uses the same immutable reservation data as the Rust Office.
use super::plan_account::OfficePlanAccountSnapshot;
use napi::{
    Error, Result,
    bindgen_prelude::{ClassInstance, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::plan_move_status::{MoveIntent, valid_seed_scope};
use reverie_contracts::plan_move_transition::ImagePreparation;

#[napi]
pub struct OfficePlanImagePreparation(ImagePreparation);

#[napi]
impl OfficePlanImagePreparation {
    #[napi(factory)]
    pub fn parse(cursor: String) -> Result<Self> {
        ImagePreparation::parse(&cursor)
            .map(Self)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn protocol_digest(&self, configured: String) -> String {
        self.0.protocol_digest(&configured).to_owned()
    }

    #[napi]
    pub fn require_image(
        &self,
        observed: String,
        active: String,
        configured: String,
    ) -> Result<&'static str> {
        self.0
            .require_image(&observed, &active, &configured)
            .map(|outcome| outcome.code())
            .map_err(Error::from_reason)
    }
}

#[napi]
pub struct OfficePlanMoveIntent(MoveIntent);

#[napi]
impl OfficePlanMoveIntent {
    #[napi(factory)]
    pub fn parse(wire: String) -> Result<Self> {
        MoveIntent::parse(&wire)
            .map(Self)
            .ok_or_else(|| Error::from_reason("Invalid plan move request"))
    }

    #[napi]
    pub fn digest(&self) -> String {
        self.0.digest().to_owned()
    }

    #[napi]
    pub fn matches_record(&self, wire: String, owner: Option<Utf16String>) -> bool {
        self.0.matches_record(&wire, owner.as_deref())
    }

    #[napi]
    pub fn purpose_refusal(&self) -> Option<&'static str> {
        self.0.purpose_refusal()
    }

    #[napi]
    pub fn source_matches_before_launch(&self, snapshot: String) -> bool {
        self.0.source_matches_before_launch(&snapshot)
    }

    #[napi]
    pub fn prepare_seed(
        &self,
        request_digest: String,
        evidence: String,
        account: ClassInstance<'_, OfficePlanAccountSnapshot>,
    ) -> Result<String> {
        let (selection, snapshot_digest) = account.reservation_account()?;
        self.0
            .prepare_seed(&request_digest, &evidence, selection, snapshot_digest)
            .map_err(Error::from_reason)
    }
}

#[napi]
pub fn office_plan_move_seed_scope(wire: String) -> bool {
    valid_seed_scope(&wire)
}
