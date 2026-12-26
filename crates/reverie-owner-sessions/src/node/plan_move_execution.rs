//! Paired-office transport for the Rust plan flight and its installed effect adapters.
use std::sync::Arc;

use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::plan_move::{
    Phase,
    activity::Lease,
    flight::{
        Action, Cursor, EffectReply, FailureAction, FailureObservation, Flight, FlightFailure,
    },
};

#[napi(object, object_to_js = false)]
pub struct OfficePlanMoveCursor {
    pub force_busy: bool,
    pub source_stop: bool,
    pub paid_dispatch: bool,
    pub destination_ready: bool,
    pub company_published: bool,
    pub handoff_submitted: bool,
}

impl From<OfficePlanMoveCursor> for Cursor {
    fn from(state: OfficePlanMoveCursor) -> Self {
        Self {
            force_busy: state.force_busy,
            source_stop: state.source_stop,
            paid_dispatch: state.paid_dispatch,
            destination_ready: state.destination_ready,
            company_published: state.company_published,
            handoff_submitted: state.handoff_submitted,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanMoveStep {
    pub action: &'static str,
    pub phase: Option<&'static str>,
}

#[napi(object)]
pub struct OfficePlanMoveRetirement {
    pub state: String,
    pub error: Option<String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanMoveEffectReply {
    pub kind: String,
    pub observation: Option<OfficePlanMoveCursor>,
    pub retirement: Option<OfficePlanMoveRetirement>,
}

pub(super) type InstalledEffects = ThreadsafeFunction<
    OfficePlanMoveStep,
    Promise<OfficePlanMoveEffectReply>,
    OfficePlanMoveStep,
    Status,
    false,
>;

pub(super) async fn drive_plan_move(
    lease: &Lease,
    mode: String,
    initial: OfficePlanMoveCursor,
    effects: InstalledEffects,
) -> Result<Option<OfficePlanMoveRetirement>> {
    let flight = Flight::new(mode.parse().map_err(Error::from_reason)?);
    let driver = lease.drive().ok_or_else(changed_flight)?;
    let effects = Arc::new(effects);
    flight
        .dispatch(initial.into(), |action| {
            let current = driver.current();
            let effects = effects.clone();
            async move {
                if !current {
                    return Err(changed_flight());
                }
                effect(&effects, action).await
            }
        })
        .await
        .map_err(|failure| match failure {
            FlightFailure::Journal(reason) => Error::from_reason(reason),
            FlightFailure::Effect(error) => error,
        })
}

fn changed_flight() -> Error {
    Error::from_reason("The original Docker move flight changed or is already running")
}

async fn effect(
    effects: &InstalledEffects,
    action: Action,
) -> Result<EffectReply<OfficePlanMoveRetirement>> {
    let step = OfficePlanMoveStep {
        action: action.code(),
        phase: action.journal_phase().map(Phase::as_str),
    };
    let reply = effects.call_async_catch(step).await?.await?;
    match (reply.kind.as_str(), reply.observation, reply.retirement) {
        ("observed", Some(state), None) => Ok(EffectReply::Observed(state.into())),
        ("retired", None, result) => Ok(EffectReply::Retired(result)),
        ("refused", None, None) => {
            Err(Error::from_reason("The installed plan move effect refused"))
        }
        _ => Err(Error::from_reason(
            "Invalid installed plan move effect reply",
        )),
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanMoveFailure {
    pub phase: String,
    pub released: bool,
    pub completed_before: bool,
    pub owner_cancelled: bool,
    pub account_changed: bool,
    pub recorded_effects: bool,
}

#[napi]
pub fn office_plan_move_failure_action(
    mode: String,
    failure: OfficePlanMoveFailure,
) -> Result<&'static str> {
    let observation = FailureObservation {
        phase: failure.phase.parse().map_err(Error::from_reason)?,
        released: failure.released,
        completed_before: failure.completed_before,
        owner_cancelled: failure.owner_cancelled,
        account_changed: failure.account_changed,
        recorded_effects: failure.recorded_effects,
    };
    Ok(
        match observation.action(mode.parse().map_err(Error::from_reason)?) {
            FailureAction::Released => "released",
            FailureAction::RetainCompletion => "retain-completion",
            FailureAction::Settle(phase) => phase.as_str(),
        },
    )
}
