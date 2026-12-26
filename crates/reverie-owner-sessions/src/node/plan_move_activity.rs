use napi::{
    Error, Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::plan_move_admission::{self, Failure, Step};
use reverie_contracts::plan_move_status::MoveIntent;
use reverie_core::plan_move::activity::{Activity, Lease};
use std::sync::Arc;

use super::plan_move_abandonment::{
    self, InstalledEffects as AbandonmentEffects, OfficePlanAbandonmentKey,
    OfficePlanAbandonmentRecord, OfficePlanMoveRefusal,
};
use super::plan_move_continuation::{
    self, JournalRead, OfficePlanContinuationRequest, OfficePlanContinuationResult, RetryEffects,
};
use super::plan_move_execution::{
    InstalledEffects, OfficePlanMoveCursor, OfficePlanMoveRetirement, drive_plan_move,
};

#[napi]
#[derive(Default)]
pub struct OfficePlanMoveActivity(Activity);

impl OfficePlanMoveActivity {
    pub(super) fn activity(&self) -> Activity {
        self.0.clone()
    }
}

#[napi]
impl OfficePlanMoveActivity {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn reserve(
        &self,
        id: String,
        employee: String,
        preparing: bool,
    ) -> Option<OfficePlanMoveLease> {
        self.0
            .reserve(id, employee, preparing)
            .map(OfficePlanMoveLease)
    }

    #[napi]
    pub async fn abandon_held(
        &self,
        key: OfficePlanAbandonmentKey,
        record: Option<OfficePlanAbandonmentRecord>,
        journal_available: bool,
        effects: AbandonmentEffects,
    ) -> napi::Result<Option<OfficePlanMoveRefusal>> {
        plan_move_abandonment::abandon_held(
            self.activity(),
            key,
            record,
            journal_available,
            effects,
        )
        .await
    }

    #[napi]
    pub async fn continue_original(
        &self,
        request: OfficePlanContinuationRequest,
        observed: Option<String>,
        read: JournalRead,
    ) -> napi::Result<OfficePlanContinuationResult> {
        plan_move_continuation::continue_original(self.activity(), request, observed, read).await
    }

    #[napi]
    pub fn busy(&self, id: String) -> bool {
        self.0.busy(&id)
    }

    #[napi]
    pub fn running(&self, id: String) -> bool {
        self.0.running(&id)
    }

    #[napi]
    pub fn any(&self) -> bool {
        self.0.any()
    }

    #[napi]
    pub fn taking_laptop(&self, employee: String, own_preparation: Option<String>) -> bool {
        self.0.taking_laptop(&employee, own_preparation.as_deref())
    }
}

#[napi]
pub struct OfficePlanMoveLease(pub(super) Lease);

type AdmissionEffects = ThreadsafeFunction<String, Promise<String>, String, Status, false>;

#[napi]
impl OfficePlanMoveLease {
    #[napi]
    pub fn revoked(&self) -> bool {
        self.0.revoked()
    }

    #[napi]
    pub fn current(&self) -> bool {
        self.0.current()
    }

    #[napi]
    pub fn start(&self) -> Option<OfficePlanMoveLease> {
        self.0.start().map(Self)
    }

    #[napi]
    pub async fn prepare_move(
        &self,
        wire: String,
        owner: Option<Utf16String>,
        effects: AdmissionEffects,
    ) -> napi::Result<OfficePlanMoveLease> {
        let intent = MoveIntent::parse(&wire)
            .ok_or_else(|| Error::from_reason("Invalid plan move request"))?;
        let effects = Arc::new(effects);
        plan_move_admission::prepare(&self.0, &intent, owner.as_deref(), |step: Step| {
            let effects = effects.clone();
            async move {
                let command = serde_json::to_string(&step)
                    .map_err(|_| Error::from_reason("Invalid plan move preparation step"))?;
                let reply = effects.call_async_catch(command).await?.await?;
                serde_json::from_str(&reply)
                    .map_err(|_| Error::from_reason("Invalid plan move preparation reply"))
            }
        })
        .await
        .map(Self)
        .map_err(|error| match error {
            Failure::Refused(reason) => Error::from_reason(reason),
            Failure::Effect(error) => error,
        })
    }

    #[napi]
    pub async fn drive_plan_move(
        &self,
        mode: String,
        initial: OfficePlanMoveCursor,
        effects: InstalledEffects,
    ) -> napi::Result<Option<OfficePlanMoveRetirement>> {
        drive_plan_move(&self.0, mode, initial, effects).await
    }

    #[napi]
    pub async fn drive_plan_retries(
        &self,
        original: String,
        mode: String,
        effects: RetryEffects,
    ) -> napi::Result<Option<OfficePlanMoveRetirement>> {
        plan_move_continuation::drive_retries(&self.0, original, mode, effects).await
    }

    #[napi]
    pub fn settle(&self) -> Option<OfficePlanMoveLease> {
        self.0.settle().map(Self)
    }

    #[napi]
    pub fn close(&self) {
        self.0.close();
    }
}
