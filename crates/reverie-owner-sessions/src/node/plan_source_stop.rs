//! Connect the native source-stop workflow to the guarded paired effects.
use super::plan_source_observation::{OfficePlanSourceRead, source_read};
use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_contracts::plan_move_transition::OriginalStop;
use reverie_host::plan_source_stop::{
    InstalledEffect, InstalledFailure, InstalledReply, StopFailure, observation_current,
    stop_installed,
};
use std::sync::Arc;

#[napi(object, object_from_js = false)]
pub struct OfficePlanSourceEffect {
    pub action: &'static str,
    pub read: Option<OfficePlanSourceRead>,
    pub arguments: Option<Vec<String>>,
    pub before: Option<String>,
    pub after: Option<String>,
    pub deadline: Option<f64>,
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanSourceReply {
    pub kind: String,
    pub output: Option<String>,
}

type InstalledEffects = ThreadsafeFunction<
    OfficePlanSourceEffect,
    Promise<OfficePlanSourceReply>,
    OfficePlanSourceEffect,
    Status,
    false,
>;

#[napi]
pub async fn office_stop_original_plan_source(
    source: String,
    deployment: String,
    box_id: String,
    effects: InstalledEffects,
) -> Result<()> {
    let original = OriginalStop::parse(&source).map_err(Error::from_reason)?;
    let effects = Arc::new(effects);
    stop_installed(original, &deployment, box_id, |action| {
        let effects = effects.clone();
        async move { effect(&effects, action).await }
    })
    .await
    .map_err(|failure| match failure {
        StopFailure::Evidence(reason) | StopFailure::Effect(InstalledFailure::Refused(reason)) => {
            Error::from_reason(reason)
        }
        StopFailure::Effect(InstalledFailure::Client(error)) => {
            Error::from_reason(error.to_string())
        }
        StopFailure::Effect(InstalledFailure::Effect(error)) => error,
    })
}

#[napi]
pub fn office_plan_stop_observation_current(deadline: f64) -> bool {
    observation_current(deadline)
}

async fn effect(effects: &InstalledEffects, action: InstalledEffect) -> Result<InstalledReply> {
    let reply = effects.call_async_catch(message(action)?).await?.await?;
    match (reply.kind.as_str(), reply.output) {
        ("read", output) => Ok(InstalledReply::Read(output)),
        ("acknowledged", None) => Ok(InstalledReply::Acknowledged),
        _ => Err(Error::from_reason(
            "The installed source effect refused or returned invalid evidence",
        )),
    }
}

fn message(action: InstalledEffect) -> Result<OfficePlanSourceEffect> {
    let mut event = OfficePlanSourceEffect {
        action: "",
        read: None,
        arguments: None,
        before: None,
        after: None,
        deadline: None,
    };
    event.action = match action {
        InstalledEffect::QualifyImage => "qualify-image",
        InstalledEffect::Read { command, arguments } => {
            event.read = Some(source_read(command, arguments)?);
            "read"
        }
        InstalledEffect::RetainStorage => "retain-storage",
        InstalledEffect::Publish { change, deadline } => {
            event.before = Some(change.before);
            event.after = Some(change.after);
            event.deadline = Some(deadline);
            "publish"
        }
        InstalledEffect::Stop {
            arguments,
            deadline,
        } => {
            event.arguments = Some(arguments);
            event.deadline = Some(deadline);
            "stop"
        }
    };
    Ok(event)
}
