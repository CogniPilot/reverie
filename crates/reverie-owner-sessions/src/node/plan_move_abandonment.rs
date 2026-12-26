//! Effect transport for native owner abandonment in the paired Office.
use std::sync::Arc;

use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::plan_move::abandonment::{self, Evidence, Failure, Key, Record};
use reverie_core::plan_move::activity::Activity;

#[napi(object, object_to_js = false)]
pub struct OfficePlanAbandonmentKey {
    pub id: String,
    pub employee: String,
    pub owner: Option<String>,
}

impl From<OfficePlanAbandonmentKey> for Key {
    fn from(value: OfficePlanAbandonmentKey) -> Self {
        Self {
            id: value.id,
            employee: value.employee,
            owner: value.owner,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanAbandonmentRecord {
    pub key: OfficePlanAbandonmentKey,
    pub request_digest: Option<String>,
    pub phase: String,
    pub docker: bool,
    pub resource: bool,
    pub owner_abandoned: bool,
}

impl TryFrom<OfficePlanAbandonmentRecord> for Record {
    type Error = Error;

    fn try_from(value: OfficePlanAbandonmentRecord) -> Result<Self> {
        Ok(Self {
            key: value.key.into(),
            request_digest: value.request_digest,
            phase: value.phase.parse().map_err(Error::from_reason)?,
            docker: value.docker,
            resource: value.resource,
            owner_abandoned: value.owner_abandoned,
        })
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanMoveRefusal {
    pub message: &'static str,
    pub status: u16,
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanAbandonmentEffect {
    pub action: &'static str,
}

pub(super) type InstalledEffects = ThreadsafeFunction<
    OfficePlanAbandonmentEffect,
    Promise<Option<OfficePlanAbandonmentRecord>>,
    OfficePlanAbandonmentEffect,
    Status,
    false,
>;

pub(super) async fn abandon_held(
    activity: Activity,
    key: OfficePlanAbandonmentKey,
    record: Option<OfficePlanAbandonmentRecord>,
    journal_available: bool,
    effects: InstalledEffects,
) -> Result<Option<OfficePlanMoveRefusal>> {
    let effects = Arc::new(effects);
    let result = abandonment::abandon(
        &activity,
        &key.into(),
        record.map(Record::try_from).transpose()?,
        journal_available,
        |effect| {
            let effects = effects.clone();
            async move { receive(&effects, effect).await }
        },
    )
    .await;
    result.err().map(rejection).transpose()
}

async fn receive(effects: &InstalledEffects, effect: abandonment::Effect) -> Result<Evidence> {
    let step = OfficePlanAbandonmentEffect {
        action: effect.code(),
    };
    let reply = effects.call_async_catch(step).await?.await?;
    match reply {
        Some(record) => Ok(Evidence::Record(record.try_into()?)),
        None => Ok(Evidence::Acknowledged),
    }
}

fn rejection(failure: Failure<Error>) -> Result<OfficePlanMoveRefusal> {
    match failure {
        Failure::Effect(error) => Err(error),
        failure => {
            let (status, message) = failure.refusal().expect("a native plan refusal");
            Ok(OfficePlanMoveRefusal { status, message })
        }
    }
}
