//! Paired-office bindings for the native boxed storage proof and read workflow.
use std::sync::Arc;

use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_contracts::boxed_storage::{Purpose, Storage};
use reverie_core::ids::ContainerId;
use reverie_host::office_storage_holder::{
    self, Effect, Evidence, HolderScope, ReadFailure, RecordedInit,
};
use serde::Serialize;
use serde_json::Value;

const UNCONFIRMED: &str = "DOCKER_STORAGE_HOLDER_UNCONFIRMED";

#[napi(object, object_to_js = false)]
pub struct OfficeStorageHolderScope {
    pub image: String,
    pub operation: String,
    pub employee: String,
    pub box_id: String,
}

#[napi]
pub fn office_storage_holder_configuration(
    source: String,
    scope: OfficeStorageHolderScope,
) -> Result<String> {
    let scope = HolderScope {
        image: &scope.image,
        operation: &scope.operation,
        employee: &scope.employee,
        box_id: &scope.box_id,
    };
    wire(&office_storage_holder::configuration(&source, scope).map_err(Error::from_reason)?)
}

#[napi]
pub fn office_inspect_storage_holder(
    output: String,
    id: String,
    expected: String,
) -> Result<String> {
    let id = container(&id)?;
    let expected = configuration(&expected)?;
    wire(&office_storage_holder::inspect(&output, &id, &expected).map_err(Error::from_reason)?)
}

#[napi]
pub fn office_boxed_storage_probe_arguments(id: String) -> Result<Vec<String>> {
    let id = container(&id)?;
    Ok([
        "exec",
        id.as_str(),
        "/opt/reverie-worker-tools/reverie-docker-resources",
        "probe-storage",
    ]
    .map(str::to_owned)
    .to_vec())
}

#[napi]
pub fn office_decode_boxed_storage(output: String, reference: bool) -> Result<String> {
    let purpose = if reference {
        Purpose::Reference
    } else {
        Purpose::Observation
    };
    wire(
        &Storage::read(&output, purpose)
            .ok_or_else(|| Error::from_reason("DOCKER_STORAGE_OBSERVATION_INVALID"))?,
    )
}

#[napi]
pub fn office_boxed_storage_matches_destination(
    held: String,
    destination: String,
    across_restart: bool,
) -> bool {
    let read = |wire: &str| {
        Storage::read(wire, Purpose::Observation)
            .or_else(|| Storage::read(wire, Purpose::Reference))
    };
    read(&held)
        .zip(read(&destination))
        .is_some_and(|(held, destination)| {
            destination.holder_start_ticks.is_none()
                && if across_restart {
                    held.home.same_across_restart(&destination.home)
                        && held.nix.same_across_restart(&destination.nix)
                } else {
                    held.same_directories(&destination)
                }
        })
}

#[napi(object, object_to_js = false)]
pub struct OfficeStorageHolderInit {
    pub pid: u32,
    pub birth: String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeHeldStorage {
    pub pid: u32,
    pub value: String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeStorageHolderEffect {
    pub action: &'static str,
    pub arguments: Option<Vec<String>>,
    pub attempt: Option<u32>,
    pub limit: Option<u32>,
    pub delay: Option<u32>,
}

impl From<Effect> for OfficeStorageHolderEffect {
    fn from(effect: Effect) -> Self {
        let (action, arguments, attempt, limit, delay) = match effect {
            Effect::Inspect(args) | Effect::Logs(args) => ("read", Some(args), None, None, None),
            Effect::Status {
                arguments,
                attempt,
                limit,
            } => ("status", Some(arguments), Some(attempt), Some(limit), None),
            Effect::Wait(delay) => ("wait", None, None, None, Some(delay)),
        };
        Self {
            action,
            arguments,
            attempt,
            limit,
            delay,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeStorageHolderEvidence {
    pub kind: String,
    pub output: Option<String>,
    pub failure: Option<String>,
    pub helper: Option<String>,
}

type InstalledEffects = ThreadsafeFunction<
    OfficeStorageHolderEffect,
    Promise<OfficeStorageHolderEvidence>,
    OfficeStorageHolderEffect,
    Status,
    false,
>;

#[napi]
pub async fn office_read_storage_holder(
    id: String,
    expected: String,
    recorded: Option<OfficeStorageHolderInit>,
    effects: InstalledEffects,
) -> Result<Option<OfficeHeldStorage>> {
    let id = container(&id)?;
    let expected = configuration(&expected)?;
    let recorded = recorded.map(|init| RecordedInit {
        pid: init.pid,
        birth: init.birth,
    });
    let effects = Arc::new(effects);
    let proof = office_storage_holder::read(&id, &expected, recorded.as_ref(), |action| {
        let effects = effects.clone();
        async move { effect(&effects, action).await }
    })
    .await
    .map_err(|failure| match failure {
        ReadFailure::Conflict(code) => Error::from_reason(code),
        ReadFailure::Status => Error::from_reason("DOCKER_STORAGE_HOLDER_STATUS"),
        ReadFailure::Effect(error) => error,
    })?;
    proof
        .map(|proof| {
            Ok(OfficeHeldStorage {
                pid: proof.pid,
                value: wire(&proof.value)?,
            })
        })
        .transpose()
}

async fn effect(effects: &InstalledEffects, action: Effect) -> Result<Evidence> {
    let reply = effects.call_async_catch(action.into()).await?.await?;
    match (
        reply.kind.as_str(),
        reply.output,
        reply.failure,
        reply.helper,
    ) {
        ("output", Some(output), None, None) => Ok(Evidence::Output(output)),
        ("status-failure", None, Some(kind), helper) => {
            let kind = serde_json::from_value(Value::String(kind))
                .map_err(|_| Error::from_reason(UNCONFIRMED))?;
            Ok(Evidence::StatusFailure { kind, helper })
        }
        ("waited", None, None, None) => Ok(Evidence::Waited),
        _ => Err(Error::from_reason(UNCONFIRMED)),
    }
}

fn configuration(wire: &str) -> Result<Value> {
    serde_json::from_str(wire).map_err(|_| Error::from_reason("DOCKER_STORAGE_ORIGINAL_CHANGED"))
}

fn container(id: &str) -> Result<ContainerId> {
    ContainerId::parse(id).map_err(|_| Error::from_reason("DOCKER_STORAGE_DESTINATION_UNKNOWN"))
}

fn wire(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Error::from_reason(UNCONFIRMED))
}
