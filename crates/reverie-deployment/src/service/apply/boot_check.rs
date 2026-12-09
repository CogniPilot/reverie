//! Run the candidate's real frontal process with only private temporary data.
//! This catches boot failures while the original website is still serving.
use super::*;

#[cfg(test)]
mod tests;

const OFFERED: &str = "org.reverie.website.boot-check";
const PROBE: &str = "/usr/local/bin/reverie-start";
const READY: Duration = Duration::from_secs(45);
const CLEANUP: Duration = Duration::from_secs(10);
const BOUNDARY: &str = "DEPLOYMENT_BOOT_CHECK_BOUNDARY_CHANGED";
const UNREADY: &str = "DEPLOYMENT_BOOT_CHECK_UNREADY";
const INTERRUPTED: &str = "DEPLOYMENT_BOOT_CHECK_INTERRUPTED";
const UNSETTLED: &str = "DEPLOYMENT_BOOT_CHECK_EFFECT_UNSETTLED";

impl DeploymentService {
    pub(super) fn check_candidate_boot(&self, operation: &Operation) -> Result<()> {
        let candidate = &operation.plan.body;
        let image = self.engine.image(model::string(candidate, "Image")?)?;
        if image["Config"]["Labels"][OFFERED] != "1" || operation.boot_rehearsed()? {
            return operation.require_boot_closed();
        }
        require(empty(&image["Config"]["Volumes"]), BOUNDARY)?;
        let (name, definition) = boot_definition(operation)?;
        self.boot_check_named(operation, &name, &definition)
    }

    /// Rollback can settle the isolated rehearsal even when live data or backup
    /// preflight is currently unavailable. It never starts a shadow container.
    pub(in crate::service) fn settle_boot_for_rollback(&self, operation: &Operation) -> Result<()> {
        if !operation.boot_check_unsettled()? {
            return Ok(());
        }
        self.claimed(operation)?;
        let (name, definition) = boot_definition(operation)?;
        require(
            operation
                .boot_effect_recorded("boot-create-attempt", &boot_attempt(&name, &definition)?)?,
            UNSETTLED,
        )?;
        match self.reconcile_boot_check(operation, &name, &definition) {
            Err(error) if error.code() == INTERRUPTED => operation.require_boot_closed(),
            result => result,
        }
    }

    fn boot_check_named(
        &self,
        operation: &Operation,
        name: &str,
        definition: &Value,
    ) -> Result<()> {
        let attempt = boot_attempt(name, definition)?;
        if operation.boot_effect_recorded("boot-create-attempt", &attempt)? {
            return self.reconcile_boot_check(operation, name, definition);
        }
        operation.record("boot-create-attempt", &attempt)?;
        let end = Instant::now() + READY;
        let id = self
            .engine
            .within_cutover(end, || self.engine.create_named(name, definition))?;
        independent_id(operation, &id)?;
        let rehearsal = self.engine.within_cutover(end, || {
            let created = self.engine.container(&id)?;
            custody(&created, definition, &id, name)?;
            require(created["State"]["Status"] == "created", BOUNDARY)?;
            operation.record("boot-created", &json!({"id":id}))?;
            self.engine.start(&id)?;
            self.await_boot_check(&id, name, definition, end)?;
            operation.record("boot-ready", &json!({"id":id}))
        });
        let removed = self.clean_boot_check(operation, &id, name, definition);
        DeploymentError::finalized(rehearsal, removed)?;
        operation.record_boot_rehearsal()
    }

    fn reconcile_boot_check(
        &self,
        operation: &Operation,
        name: &str,
        definition: &Value,
    ) -> Result<()> {
        let known = operation.boot_check_id()?;
        let observed = self.engine.within_cutover(Instant::now() + CLEANUP, || {
            self.engine.named_or_absent(name)
        })?;
        let id = match (known.as_deref(), &observed) {
            (None, None) => return Err(DeploymentError::new(UNSETTLED)),
            (Some(id), _) => id,
            (None, Some(current)) => model::cid(model::string(current, "Id")?)?,
        };
        independent_id(operation, id)?;
        if let Some(current) = &observed {
            custody(current, definition, id, name)?;
            if known.is_none() {
                operation.record("boot-created", &json!({"id":id}))?;
            }
        }
        self.clean_boot_check(operation, id, name, definition)?;
        require(
            operation.boot_effect_recorded("boot-ready", &json!({"id":id}))?,
            INTERRUPTED,
        )?;
        operation.record_boot_rehearsal()
    }

    fn clean_boot_check(
        &self,
        operation: &Operation,
        id: &str,
        name: &str,
        definition: &Value,
    ) -> Result<()> {
        if operation.boot_check_closed()? {
            return Ok(());
        }
        self.engine.within_cutover(Instant::now() + CLEANUP, || {
            let Some(current) = self.engine.container_or_absent(id)? else {
                require(operation.boot_check_id()?.as_deref() == Some(id), UNSETTLED)?;
                return operation.record("boot-closed", &json!({"id":id}));
            };
            custody(&current, definition, id, name)?;
            match operation.boot_check_id()? {
                Some(expected) => require(expected == id, BOUNDARY)?,
                None => operation.record("boot-created", &json!({"id":id}))?,
            }
            let attempt = json!({"id":id});
            require(
                !operation.boot_effect_recorded("boot-remove-attempt", &attempt)?,
                UNSETTLED,
            )?;
            operation.record("boot-remove-attempt", &attempt)?;
            self.engine.remove(id)?;
            self.engine.require_absent_container(id)?;
            operation.record("boot-closed", &attempt)
        })
    }

    fn await_boot_check(
        &self,
        id: &str,
        name: &str,
        definition: &Value,
        end: Instant,
    ) -> Result<()> {
        while Instant::now() < end {
            let current = self.engine.container(id)?;
            if reports_ready(&current, definition, id, name)? {
                self.process_tree(id, true)?;
                let after = self.engine.container(id)?;
                require(
                    reports_ready(&after, definition, id, name)?
                        && current["State"]["Pid"] == after["State"]["Pid"]
                        && current["State"]["StartedAt"] == after["State"]["StartedAt"],
                    BOUNDARY,
                )?;
                return Ok(());
            }
            std::thread::sleep(
                Duration::from_millis(100).min(end.saturating_duration_since(Instant::now())),
            );
        }
        Err(DeploymentError::new(UNREADY))
    }
}

fn boot_definition(operation: &Operation) -> Result<(String, Value)> {
    let name = format!("reverie-boot-check-{}", operation.plan.operation);
    let mut definition = body(&operation.plan.body)?;
    definition["Labels"]["org.reverie.deployment.operation"] = json!(operation.plan.operation);
    Ok((name, definition))
}

fn boot_attempt(name: &str, definition: &Value) -> Result<Value> {
    let digest = crate::installation::digest(&serde_json::to_vec(definition)?);
    Ok(json!({"name":name,"definitionSHA256":digest}))
}

fn independent_id(operation: &Operation, id: &str) -> Result<()> {
    require(
        id != model::string(&operation.plan.source, "Id")? && id != operation.candidate()?,
        BOUNDARY,
    )
}

fn reports_ready(actual: &Value, definition: &Value, id: &str, name: &str) -> Result<bool> {
    custody(actual, definition, id, name)?;
    let state = &actual["State"];
    require(
        state["Running"] == true
            && state["Status"] == "running"
            && state["Paused"] == false
            && state["Restarting"] == false
            && state["Pid"].as_u64().is_some_and(|pid| pid > 0)
            && state["StartedAt"]
                .as_str()
                .is_some_and(|started| !started.is_empty()),
        UNREADY,
    )?;
    Ok(actual["State"]["Health"]["Status"] == "healthy")
}

fn empty(value: &Value) -> bool {
    value.is_null()
        || value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(serde_json::Map::is_empty)
}

fn body(candidate: &Value) -> Result<Value> {
    let user = model::string(candidate, "User")?;
    let (uid, gid) = user
        .split_once(':')
        .ok_or_else(|| DeploymentError::new(BOUNDARY))?;
    require(
        [uid, gid].iter().all(|part| {
            part.parse::<u32>()
                .is_ok_and(|number| number != 0 && number.to_string() == *part)
        }),
        BOUNDARY,
    )?;
    let tmpfs = [
        ("/instances/default", "256m"),
        ("/home/agent", "64m"),
        ("/scratch", "64m"),
        ("/reverie_workspace", "32m"),
        ("/run", "32m"),
        ("/tmp", "64m"),
    ]
    .into_iter()
    .map(|(path, size)| {
        (
            path.to_owned(),
            Value::String(format!(
                "rw,nodev,nosuid,noexec,mode=0700,uid={uid},gid={gid},size={size}"
            )),
        )
    })
    .collect::<serde_json::Map<_, _>>();
    Ok(json!({
        "Image":model::string(candidate,"Image")?, "User":user,
        "Entrypoint":candidate["Entrypoint"],
        "Cmd":["reverie","web","--host","127.0.0.1","--port","3000"],
        "WorkingDir":"/reverie_workspace", "NetworkDisabled":true,
        "Env":["REVERIE_KOKORO_ENABLED=0","REVERIE_VOICE_ENABLED=0","REVERIE_MODEL_RELAY_MANAGED=1","REVERIE_TAILSCALE=0"],
        "Labels":{"org.reverie.deployment.purpose":"boot-check"},
        "Healthcheck":{"Test":["CMD",PROBE,"--check-local-boot"],"Interval":500_000_000,"Timeout":2_000_000_000,"Retries":2},
        "HostConfig":{
            "NetworkMode":"none","IpcMode":"private","CgroupnsMode":"private","Runtime":"runc",
            "ReadonlyRootfs":true,"CapDrop":["ALL"],
            "SecurityOpt":["no-new-privileges:true"],"Tmpfs":tmpfs,"Memory":1_u64 << 30,"MemorySwap":1_u64 << 30,
            "PidsLimit":256,"RestartPolicy":{"Name":"no"},"LogConfig":{"Type":"none","Config":{}}
        }
    }))
}

fn custody(actual: &Value, definition: &Value, id: &str, name: &str) -> Result<()> {
    require(
        actual["Id"] == id
            && actual["Image"] == definition["Image"]
            && actual["Name"] == format!("/{name}"),
        BOUNDARY,
    )?;
    let host = &actual["HostConfig"];
    let expected = &definition["HostConfig"];
    for field in [
        "NetworkMode",
        "IpcMode",
        "CgroupnsMode",
        "Runtime",
        "ReadonlyRootfs",
        "CapDrop",
        "SecurityOpt",
        "Tmpfs",
        "Memory",
        "MemorySwap",
        "PidsLimit",
        "LogConfig",
    ] {
        require(host[field] == expected[field], BOUNDARY)?;
    }
    for field in [
        "Binds",
        "Mounts",
        "PortBindings",
        "Devices",
        "DeviceRequests",
        "DeviceCgroupRules",
        "CapAdd",
        "GroupAdd",
        "VolumesFrom",
    ] {
        require(empty(&host[field]), BOUNDARY)?;
    }
    require(
        host["Privileged"] == false
            && host["RestartPolicy"]["Name"] == "no"
            && matches!(host["PidMode"].as_str(), Some("" | "private"))
            && empty(&actual["NetworkSettings"]["Ports"])
            && empty(&actual["NetworkSettings"]["Networks"]),
        BOUNDARY,
    )?;
    check_mounts(&actual["Mounts"], &definition["HostConfig"]["Tmpfs"])?;
    for field in ["User", "Entrypoint", "Cmd", "NetworkDisabled"] {
        require(actual["Config"][field] == definition[field], BOUNDARY)?;
    }
    require(
        definition["Labels"].as_object().is_some_and(|labels| {
            labels
                .iter()
                .all(|(key, value)| actual["Config"]["Labels"][key] == *value)
        }),
        BOUNDARY,
    )?;
    for field in ["Test", "Interval", "Timeout", "Retries"] {
        require(
            actual["Config"]["Healthcheck"][field] == definition["Healthcheck"][field],
            BOUNDARY,
        )?;
    }
    Ok(())
}

fn check_mounts(actual: &Value, configured: &Value) -> Result<()> {
    if empty(actual) {
        return Ok(()); // Engine versions that report these only in HostConfig.Tmpfs.
    }
    let rows = actual
        .as_array()
        .ok_or_else(|| DeploymentError::new(BOUNDARY))?;
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        let destination = model::string(row, "Destination")?;
        require(
            row["Type"] == "tmpfs"
                && row["Source"] == ""
                && row["RW"] == true
                && !configured[destination].is_null()
                && seen.insert(destination),
            BOUNDARY,
        )?;
    }
    require(
        seen.len()
            == configured
                .as_object()
                .expect("constructed temporary mounts")
                .len(),
        BOUNDARY,
    )
}
