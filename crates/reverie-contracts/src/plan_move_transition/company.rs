//! The company writer and dispatch actor use the same target projection.
use super::{
    Object, Result, Value, cursor_wire,
    evidence::{required, string},
    fields_equal, require, same,
};
use crate::{
    docker_worker_selection::{digest_value, publication_binding},
    js_json,
};

const CHANGED: &str = "The original company publication changed";

pub fn require_company_target(
    source: &Object,
    original: &Object,
    target: &Object,
    work: &Object,
) -> Result<()> {
    let destination = required(work, "destination")?;
    let image = required(target, "workerImage")?;
    require_target_assignment(source, target, work)?;
    require(
        destination.get("containerId") != original.get("containerId")
            && image.get("imageId").is_some()
            && same(destination.get("imageId"), image.get("imageId")),
        CHANGED,
    )
}

pub(super) fn require_target_assignment(
    source: &Object,
    target: &Object,
    work: &Object,
) -> Result<()> {
    let request = required(work, "request")?;
    let account = required(required(work, "planReplacement")?, "account")?;
    require(
        work.get("employeeId").is_some()
            && fields_equal(work, source, &["employeeId", "owner"])
            && [
                "sessionId",
                "sessionGeneration",
                "operationId",
                "credentialId",
                "accountId",
                "provider",
            ]
            .iter()
            .all(|field| target.get(field).is_some())
            && fields_equal(
                request,
                target,
                &["sessionId", "sessionGeneration", "operationId"],
            )
            && same(work.get("credentialId"), target.get("credentialId"))
            && same(account.get("id"), target.get("accountId"))
            && same(account.get("provider"), target.get("provider")),
        CHANGED,
    )
}

pub fn company_target_projection(work: &Object, template: &Value) -> Option<(Value, String)> {
    let binding = publication_binding(&cursor_wire(work))?;
    let binding = js_json::parse_unique(&binding, 128).ok()?;
    let mut issued = work.clone();
    issued.set("phase", string("provider-issued"));
    let mut payload = Object::default();
    payload.set("row", Value::Object(issued));
    payload.set("binding", binding.clone());
    payload.set("templateDigest", template.clone());
    Some((binding, digest_value(&Value::Object(payload))))
}
