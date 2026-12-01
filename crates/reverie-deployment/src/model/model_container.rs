//! The office's GPU moves to its model container at the next update.
//!
//! An office container that requests the GPU for its own local model cannot be started while the
//! GPU cannot be attached. Its update therefore records the candidate without that one CDI device
//! request and with `REVERIE_MODEL_CONTAINER_GPU` naming the device instead. The new office makes,
//! starts and supervises the model container that holds the device itself, through its own Engine
//! port (`apps/web/src/office-model-container.ts`), as it makes each new employee's network: the
//! container is derived from the office's own image, user, folders and key, so the office can make
//! it again whenever it is missing, and nothing of it has to be carried over. Every other grant,
//! identity, key, folder and setting is kept as before. An office that requests the GPU in any
//! other form (more than one device, a non-CDI request, options), or without a local model, keeps
//! it as it is.
use super::*;

/// The environment setting that names the model container's GPU.
pub(crate) const GPU_ENV: &str = "REVERIE_MODEL_CONTAINER_GPU";
const INVALID: &str = "DEPLOYMENT_MODEL_CONTAINER_INVALID";

/// The model container of an office whose GPU is in it, as a preview shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelContainerPreview {
    /// The model container's name: the office's own with `-model` added.
    pub name: String,
    /// The CDI device it requests.
    pub gpu: String,
    /// This update takes that device out of the office container.
    pub moved_from_office: bool,
}

fn empty(value: &Value) -> bool {
    value.is_null()
        || value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(serde_json::Map::is_empty)
}

/// The device of a request that asks for exactly one CDI device and nothing else.
fn single_cdi(request: &Value) -> Option<String> {
    let [device] = request["DeviceIDs"].as_array()?.as_slice() else {
        return None;
    };
    let device = reverie_core::device_policy::NvidiaCdiDevice::parse(device.as_str()?).ok()?;
    (request["Driver"] == "cdi"
        && (request["Count"].is_null() || request["Count"] == 0)
        && empty(&request["Capabilities"])
        && empty(&request["Options"]))
    .then(|| device.as_str().to_owned())
}

/// The one CDI device the office container requests for its own local model, which the update
/// moves to the model container; `None` for an office that keeps its device requests as they are.
pub(super) fn office_gpu(source: &Value) -> Result<Option<String>> {
    let requests = &source["HostConfig"]["DeviceRequests"];
    if empty(requests) {
        return Ok(None);
    }
    let env = environment(&source["Config"])?;
    if env.get("REVERIE_LOCAL_MODEL").is_none_or(String::is_empty) {
        return Ok(None);
    }
    Ok(match requests.as_array().map(Vec::as_slice) {
        Some([request]) => single_cdi(request),
        _ => None,
    })
}

/// The office's host configuration without its own GPU request.
pub(super) fn without_office_gpu(host: &mut Value) {
    host["DeviceRequests"] = Value::Null;
}

/// The model container's GPU a recorded request names. A request without an environment, as
/// some historical test plans are, names none.
fn named_gpu(body: &Value) -> Result<Option<String>> {
    if body["Env"].is_null() {
        return Ok(None);
    }
    Ok(environment(body)?.get(GPU_ENV).cloned())
}

/// Whether a recorded request moved the source's GPU to the model container, checked against the
/// source: the device it names is the one the source requested, and the request asks for none.
/// A historical request that kept the device is valid as it was recorded.
pub(crate) fn moved(source: &Value, body: &Value) -> Result<bool> {
    let named = named_gpu(body)?;
    match (office_gpu(source)?, named) {
        (Some(device), Some(named)) => {
            require(
                named == device && empty(&body["HostConfig"]["DeviceRequests"]),
                INVALID,
            )?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// What a recorded request means for the model container, as its preview shows it.
pub(crate) fn preview(
    source: &Value,
    body: &Value,
    office: &str,
) -> Result<Option<ModelContainerPreview>> {
    let Some(gpu) = named_gpu(body)? else {
        return Ok(None);
    };
    require(
        reverie_core::device_policy::NvidiaCdiDevice::parse(&gpu).is_ok()
            && empty(&body["HostConfig"]["DeviceRequests"]),
        INVALID,
    )?;
    Ok(Some(ModelContainerPreview {
        name: name(office),
        gpu,
        moved_from_office: moved(source, body)?,
    }))
}

/// Whether a recorded request whose preview has no model container is valid as it was recorded.
/// An update tool that predates the preview field copied the request of an office whose GPU was
/// already in its model container: the request names the same device the source names and moves
/// nothing. Such a plan stays readable, so a historical update that still holds the deployment
/// claim can hand it to the next one.
pub(crate) fn recorded_before_preview(source: &Value, body: &Value) -> Result<bool> {
    if source["Config"]["Env"].is_null() {
        return Ok(false);
    }
    let carried = environment(&source["Config"])?.get(GPU_ENV).cloned();
    Ok(carried.is_some() && named_gpu(body)? == carried && !moved(source, body)?)
}

/// The model container's name for an office.
pub(crate) fn name(office: &str) -> String {
    format!("{office}-model")
}

/// The labels the office gives its model container (`office-model-container.ts`).
pub(crate) fn made_by(container: &Value, office: &str) -> bool {
    let labels = &container["Config"]["Labels"];
    container["Name"] == format!("/{}", name(office))
        && labels["org.reverie.purpose"] == "office-model-v1"
        && labels["reverie.office.model.office"] == office
}

#[cfg(test)]
mod tests;
