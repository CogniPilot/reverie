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

impl DeploymentService {
    pub(super) fn check_candidate_boot(&self, operation: &Operation) -> Result<()> {
        let candidate = &operation.plan.body;
        let image = self.engine.image(model::string(candidate, "Image")?)?;
        if image["Config"]["Labels"][OFFERED] != "1" || operation.boot_rehearsed()? {
            return Ok(());
        }
        let definition = body(candidate, &image)?;
        let name = format!("reverie-boot-check-{}", new_id()?);
        let end = Instant::now() + READY;
        let id = self
            .engine
            .within_cutover(end, || self.engine.create_named(&name, &definition))?;
        let rehearsal = self.engine.within_cutover(end, || {
            let created = self.engine.container(&id)?;
            custody(&created, &definition, &id, &name)?;
            require(created["State"]["Status"] == "created", BOUNDARY)?;
            self.engine.start(&id)?;
            self.await_boot_check(&id, &name, &definition, end)
        });
        let removed = self.engine.within_cutover(Instant::now() + CLEANUP, || {
            self.engine.remove(&id)?;
            self.engine.require_absent_container(&id)
        });
        DeploymentError::finalized(rehearsal, removed)?;
        operation.record_boot_rehearsal()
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
                return self.process_tree(id, true);
            }
            std::thread::sleep(
                Duration::from_millis(100).min(end.saturating_duration_since(Instant::now())),
            );
        }
        Err(DeploymentError::new(UNREADY))
    }
}

fn reports_ready(actual: &Value, definition: &Value, id: &str, name: &str) -> Result<bool> {
    custody(actual, definition, id, name)?;
    require(actual["State"]["Running"] == true, UNREADY)?;
    Ok(actual["State"]["Health"]["Status"] == "healthy")
}

fn empty(value: &Value) -> bool {
    value.is_null()
        || value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(serde_json::Map::is_empty)
}

fn body(candidate: &Value, image: &Value) -> Result<Value> {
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
    require(empty(&image["Config"]["Volumes"]), BOUNDARY)?;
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
