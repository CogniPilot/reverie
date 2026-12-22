//! Paired Office adapters for the native continuation and retry drivers.
use super::{
    plan_move::journal_error, plan_move_abandonment::OfficePlanMoveRefusal,
    plan_move_activity::OfficePlanMoveLease, plan_move_execution::OfficePlanMoveRetirement,
};
use napi::{
    Error, Result, Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::plan_move::{
    activity::{Activity, Lease},
    continuation::{self, Action, Attempt, Failure, Reply, RetryFailure, Target},
};
use reverie_store::plan_move_journal::actor;
use std::sync::Arc;

#[napi(object, object_to_js = false)]
pub struct OfficePlanContinuationTarget {
    pub old_session: String,
    pub new_session: Option<String>,
    pub account: String,
}

impl From<OfficePlanContinuationTarget> for Target {
    fn from(target: OfficePlanContinuationTarget) -> Self {
        Self {
            old_session: target.old_session,
            new_session: target.new_session,
            account: target.account,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanContinuationRequest {
    pub id: String,
    pub owner: Option<Utf16String>,
    pub target: OfficePlanContinuationTarget,
    pub retirement_pending: bool,
    pub actor_available: bool,
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanContinuationResult {
    pub lease: Option<OfficePlanMoveLease>,
    pub phase: Option<&'static str>,
    pub mode: Option<&'static str>,
    pub refusal: Option<OfficePlanMoveRefusal>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanContinuationRead {
    pub action: &'static str,
}

pub(super) type JournalRead = ThreadsafeFunction<
    OfficePlanContinuationRead,
    Promise<String>,
    OfficePlanContinuationRead,
    Status,
    false,
>;

enum JournalReadFailure {
    Adapter(Error),
    Changed,
}

pub(super) async fn continue_original(
    activity: Activity,
    request: OfficePlanContinuationRequest,
    observed: Option<String>,
    read: JournalRead,
) -> Result<OfficePlanContinuationResult> {
    let result = continuation::admit(
        &activity,
        (request.id, request.owner.map(|owner| owner.to_vec())),
        request.target.into(),
        observed
            .as_deref()
            .map(actor::continuation)
            .transpose()
            .map_err(journal_error)?,
        request.retirement_pending,
        request.actor_available,
        || async move {
            let row = read
                .call_async_catch(OfficePlanContinuationRead { action: "read" })
                .await
                .map_err(JournalReadFailure::Adapter)?
                .await
                .map_err(JournalReadFailure::Adapter)?;
            actor::continuation(&row).map_err(|_| JournalReadFailure::Changed)
        },
    )
    .await;
    match result {
        Ok(ready) => Ok(OfficePlanContinuationResult {
            lease: Some(OfficePlanMoveLease(ready.lease)),
            phase: Some(ready.phase.as_str()),
            mode: Some(ready.mode.code()),
            refusal: None,
        }),
        Err(Failure::Read(JournalReadFailure::Adapter(error))) => Err(error),
        Err(failure) => {
            let failure = match failure {
                Failure::Read(JournalReadFailure::Changed) => Failure::JournalChanged,
                other => other,
            };
            let (status, message) = failure.refusal().expect("a native continuation refusal");
            Ok(OfficePlanContinuationResult {
                lease: None,
                phase: None,
                mode: None,
                refusal: Some(OfficePlanMoveRefusal { message, status }),
            })
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanRetryStep {
    pub action: &'static str,
    pub delay_ms: Option<u32>,
    pub mode: Option<&'static str>,
}

impl From<Action> for OfficePlanRetryStep {
    fn from(step: Action) -> Self {
        match step {
            Action::Run(mode) => Self {
                action: "run",
                delay_ms: None,
                mode: Some(mode.code()),
            },
            Action::Backoff(delay) => Self {
                action: "wait",
                delay_ms: Some(delay),
                mode: None,
            },
            Action::Read => Self {
                action: "read",
                delay_ms: None,
                mode: None,
            },
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanRetryAttempt {
    pub phase: String,
    pub error: Option<String>,
    pub retirement: Option<OfficePlanMoveRetirement>,
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanRetryResult {
    pub kind: String,
    pub attempt: Option<OfficePlanRetryAttempt>,
    pub journal: Option<String>,
}

pub(super) type RetryEffects = ThreadsafeFunction<
    OfficePlanRetryStep,
    Promise<OfficePlanRetryResult>,
    OfficePlanRetryStep,
    Status,
    false,
>;

pub(super) async fn drive_retries(
    lease: &Lease,
    original: String,
    mode: String,
    effects: RetryEffects,
) -> Result<Option<OfficePlanMoveRetirement>> {
    let driver = lease
        .drive_retries()
        .ok_or_else(|| Error::from_reason("The original recovery flight changed"))?;
    let effects = Arc::new(effects);
    continuation::retry_original(
        &actor::continuation(&original)
            .map_err(journal_error)?
            .original,
        mode.parse().map_err(Error::from_reason)?,
        || driver.current(),
        |action| {
            let effects = effects.clone();
            async move { receive_retry(&effects, action).await }
        },
    )
    .await
    .map_err(|error| match error {
        RetryFailure::Effect(error) => error,
        RetryFailure::JournalChanged => journal_changed(),
        RetryFailure::UnexpectedReply => {
            Error::from_reason("Invalid installed plan retry effect reply")
        }
    })
}

async fn receive_retry(
    effects: &RetryEffects,
    action: Action,
) -> Result<Reply<OfficePlanMoveRetirement>> {
    let reply = effects.call_async_catch(action.into()).await?.await?;
    match (reply.kind.as_str(), reply.attempt, reply.journal) {
        ("attempt", Some(attempt), None) => Ok(Reply::Attempt(Attempt {
            phase: attempt.phase.parse().map_err(Error::from_reason)?,
            error: attempt.error,
            retirement: attempt.retirement,
        })),
        ("waited", None, None) => Ok(Reply::Waited),
        ("journal", None, Some(record)) => Ok(Reply::Journal(
            actor::continuation(&record).map_err(|_| journal_changed())?,
        )),
        _ => Err(Error::from_reason(
            "The installed plan retry effect refused or returned invalid evidence",
        )),
    }
}

fn journal_changed() -> Error {
    let (_, message) = Failure::<Error>::JournalChanged
        .refusal()
        .expect("a changed journal has a public refusal");
    Error::from_reason(message)
}
