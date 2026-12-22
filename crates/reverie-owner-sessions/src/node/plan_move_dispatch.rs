//! Paired transport for replacement launch, verification and handoff.
use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::plan_move_dispatch::{
    self, Refusal, completion, identity, identity_helper, provision,
};
use serde::{Serialize, de::DeserializeOwned};

type InstalledEffects = ThreadsafeFunction<String, Promise<String>, String, Status, false>;

#[napi]
pub async fn office_dispatch_plan_target(cursor: String, effects: InstalledEffects) -> Result<()> {
    plan_move_dispatch::dispatch(&cursor, |step| call(&effects, step))
        .await
        .map_err(refusal)
}

#[napi]
pub async fn office_provision_plan_target(cursor: String, effects: InstalledEffects) -> Result<()> {
    provision::prepare(&cursor, |step| call(&effects, step))
        .await
        .map_err(refusal)
}

#[napi]
pub async fn office_install_plan_target_identity(
    cursor: String,
    effects: InstalledEffects,
) -> Result<()> {
    identity::install(&cursor, |step| call(&effects, step))
        .await
        .map_err(refusal)
}

#[napi]
pub async fn office_run_plan_identity_helper(
    request: String,
    effects: InstalledEffects,
) -> Result<String> {
    let result = match identity_helper::install(&request, |step| call(&effects, step)).await {
        Ok(receipt) => serde_json::json!({ "receipt": receipt }),
        Err(Refusal::Evidence(reason)) => serde_json::json!({ "error": reason }),
        Err(Refusal::Effect(error)) => return Err(error),
    };
    Ok(result.to_string())
}

#[napi]
pub async fn office_verify_plan_target(cursor: String, effects: InstalledEffects) -> Result<()> {
    completion::verify(&cursor, |step| call(&effects, step))
        .await
        .map_err(refusal)
}

#[napi]
pub async fn office_finalize_plan_target(cursor: String, effects: InstalledEffects) -> Result<()> {
    completion::finalize(&cursor, |step| call(&effects, step))
        .await
        .map_err(refusal)
}

async fn call<R: DeserializeOwned>(effects: &InstalledEffects, step: impl Serialize) -> Result<R> {
    let wire = serde_json::to_string(&step)
        .map_err(|_| Error::from_reason("Invalid plan target effect"))?;
    let reply = effects.call_async_catch(wire).await?.await?;
    serde_json::from_str(&reply).map_err(|_| Error::from_reason("Invalid plan target receipt"))
}

fn refusal(failure: Refusal<Error>) -> Error {
    match failure {
        Refusal::Evidence(reason) => Error::from_reason(reason),
        Refusal::Effect(error) => error,
    }
}
