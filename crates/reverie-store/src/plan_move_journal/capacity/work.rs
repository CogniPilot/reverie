use super::{material::Material, *};

const ROLES: [&str; 5] = [
    "storage-holder",
    "anchor",
    "pool-helper",
    "leaf-helper",
    "identity-helper",
];

pub(super) fn maximum(witness: &Witness<'_>, material: &Material) -> Result<Object> {
    let target = witness.target;
    let policy = policy();
    let image = field(child(target, "workerImage")?, "imageId")?;
    let source_id = field(witness.original, "containerId")?;
    let mut request = child(witness.record, "request")?.clone();
    request.set("operationId", field(target, "operationId")?);
    request.set("sessionId", field(target, "sessionId")?);
    request.set("sessionGeneration", field(target, "sessionGeneration")?);
    request.set("containerId", source_id.clone());
    request.set("imageId", field(witness.original, "imageId")?);
    request.set("expectedPolicyDigest", text(&digest_value(&policy)));
    request.set("expectedDestinationImageId", image.clone());
    request.set("enterOffice", Value::Bool(false));
    let mut destination = witness.original.clone();
    destination.set(
        "containerId",
        if source_id == hex() {
            text(&"e".repeat(64))
        } else {
            hex()
        },
    );
    destination.set("imageId", image.clone());
    destination.set("deployment", text(&"z".repeat(100)));
    destination.set("sessionId", field(target, "sessionId")?);
    for field in ["mountDigest", "storageDigest", "configurationDigest"] {
        destination.set(field, hex());
    }
    let mut work = obj!(
        "version" => number(3.0), "purpose" => text("docker-employee-plan-replacement-v3"),
        "employeeId" => field(witness.record, "employeeId")?, "request" => Value::Object(request),
        "sourceDigest" => hex(), "providerSourceDigest" => hex(), "original" => Value::Object(witness.original.clone()),
        "workerImage" => field(target, "workerImage")?, "policy" => policy,
        "credentialId" => field(target, "credentialId")?, "tasks" => tasks(&image),
        "ephemeralRestoration" => ephemeral(witness, &image)?, "phase" => text("destination-issued"),
        "pool" => value!("containerId" => hex(), "cgroupParent" => zeroes(4096), "policyDigest" => hex(), "physicalDigest" => hex()),
        "destination" => Value::Object(destination), "planReplacement" => provenance(witness, material)?,
    );
    if let Some(owner) = witness.record.get("owner") {
        work.set("owner", owner.clone());
    }
    Ok(work)
}

fn provenance(witness: &Witness<'_>, material: &Material) -> Result<Value> {
    let mut provenance = obj!(
        "version" => number(1.0), "purpose" => text("docker-plan-replacement-provenance-v1"),
        "moveId" => field(witness.seed, "moveId")?,
        "source" => value!(
            "binding" => field(witness.source, "binding")?,
            "continuationDigest" => text(&digest_value(&Value::Object(witness.record.clone()))),
            "providerSourceDigest" => field(witness.source, "providerSourceDigest")?,
            "ephemeralSessionId" => field(witness.original, "sessionId")?,
            "networkIds" => Value::Array((0..16).map(|n| text(&format!("{}{n:x}", "f".repeat(63)))).collect()),
        ),
        "account" => value!("id" => field(witness.target, "accountId")?, "provider" => field(witness.target, "provider")?,
            "projectionDigest" => material.projection_digest.clone(), "contextDigest" => material.context_digest.clone()),
    );
    if let Some(namespace) = witness.target.get("runtimeNamespace") {
        provenance.set("runtimeNamespace", namespace.clone());
    }
    Ok(Value::Object(provenance))
}

fn policy() -> Value {
    let shared = obj!(
        "memoryMaxBytes" => number(MAX), "swapMaxBytes" => number(MAX),
        "pidsMax" => number(1048576.0), "cpuWeight" => number(10000.0),
        "allowedCpus" => Value::Array((3840..4096).map(|n| number(f64::from(n))).collect()),
    );
    let mut policy = shared.clone();
    policy.set("memoryHighBytes", number(MAX));
    policy.set("pool", Value::Object(shared));
    Value::Object(policy)
}

fn tasks(image: &Value) -> Value {
    let name = text(&format!("reverie-boxed-{}", "z".repeat(100)));
    Value::Array(
        ROLES
            .iter()
            .map(|role| {
                value!(
                    "role" => text(role), "name" => name.clone(), "imageId" => image.clone(),
                    "configurationDigest" => hex(), "phase" => text("completed"),
                    "containerId" => hex(), "resultDigest" => hex(),
                )
            })
            .collect(),
    )
}

pub(super) fn published(mut work: Object) -> Result<Object> {
    work.set("phase", text("ready"));
    let Some(Value::Array(tasks)) = work.get_mut("tasks") else {
        return Err(INVALID);
    };
    for task in tasks.iter_mut().take(2) {
        let Value::Object(task) = task else {
            return Err(INVALID);
        };
        task.remove_named("resultDigest");
        task.set("phase", text("running"));
        task.set("initPid", number(MAX));
        task.set("initStartTicks", decimal());
    }
    Ok(work)
}

fn ephemeral(witness: &Witness<'_>, image: &Value) -> Result<Value> {
    let directory = value!("dev" => decimal(), "ino" => decimal(),
        "uid" => number(MAX), "gid" => number(MAX), "mode" => number(448.0));
    let request = obj!(
        "version" => number(1.0), "purpose" => text("reverie-ephemeral-directory-restore-v1"),
        "operationId" => field(witness.target, "operationId")?, "employeeId" => field(witness.record, "employeeId")?,
        "sessionId" => field(witness.original, "sessionId")?, "sessionGeneration" => field(witness.target, "sessionGeneration")?,
        "invocation" => number(MAX), "layout" => text("operator-sessions"), "root" => directory.clone(),
    );
    let mut ack = request.clone();
    ack.set("purpose", text("reverie-ephemeral-directories-ready-v1"));
    ack.set("sessionGeneration", number(MAX));
    ack.set("scratch", directory.clone());
    ack.set("tmp", directory);
    let ack = Value::Object(ack);
    let attempts = (1..=32)
        .map(|ordinal| attempt(&request, ordinal, image, &ack))
        .collect();
    Ok(value!(
        "version" => number(1.0), "purpose" => text("reverie-ephemeral-restoration-v1"),
        "attempts" => Value::Array(attempts),
        "continuation" => value!("attemptOrdinal" => number(32.0), "invocation" => number(MAX),
            "phase" => text("completed"), "containerId" => hex(), "ack" => ack),
    ))
}

fn attempt(request: &Object, ordinal: u32, image: &Value, ack: &Value) -> Value {
    let ordinal = number(f64::from(ordinal));
    let mut request = request.clone();
    request.set("invocation", ordinal.clone());
    request.set(
        "forbidden",
        Value::Array(vec![value!("dev" => decimal(), "ino" => decimal()); 16]),
    );
    value!(
        "ordinal" => ordinal, "name" => text(&format!("reverie-boxed-ephemeral-{}", "f".repeat(64))),
        "imageId" => image.clone(), "configurationDigest" => hex(), "rootSource" => zeroes(4096),
        "request" => Value::Object(request), "phase" => text("completed"), "containerId" => hex(), "ack" => ack.clone(),
    )
}
