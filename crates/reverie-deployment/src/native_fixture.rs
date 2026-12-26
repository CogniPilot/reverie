//! Explicitly requested integration control. Never targets a registered office.
use super::*;
use crate::engine::Engine;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Seek},
    net::TcpListener,
    num::NonZeroU32,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const BOXED_BACKEND: &str = "REVERIE_RUNTIME_BACKEND=boxed-docker-v1";
const FIXTURE_WORKER_SOCKET: &str = "REVERIE_WORKER_SOCKET=/run/reverie-fixture-no-worker.sock";
const FIXTURE_BINDS: [(&str, &str); 2] = [("data", "/instances/default"), ("home", "/home/agent")];
const TRIAL_CONTROL: (&str, &str) = ("runtime/control", "/run/reverie-control");
const CUTOVER_SECONDS: u32 = 60;
const FIXTURE_ENV: &[(&str, &str)] = &[
    ("HOME", "/home/agent"),
    ("TMPDIR", "/home/agent/tmp"),
    ("REVERIE_SHARED_WORKSPACE_PATH", "/home/agent/workspace"),
    (
        "REVERIE_SHARED_ATTACHMENTS_PATH",
        "/home/agent/workspace/attachments",
    ),
    ("REVERIE_DATA", "/instances/default"),
    ("REVERIE_DATA_DIR", "/instances/default/console"),
    ("REVERIE_INSTALL_CLIS", "none"),
    ("REVERIE_KOKORO_ENABLED", "0"),
    ("REVERIE_VOICE_ENABLED", "0"),
    ("REVERIE_MODEL_RELAY_MANAGED", "1"),
    ("REVERIE_TAILSCALE", "0"),
];

struct Fixture {
    root: PathBuf,
    name: String,
    port: u16,
    engine: Engine,
    ids: Vec<String>,
    names: BTreeSet<String>,
    trial_control: bool,
}
impl Fixture {
    fn capture() -> Result<Self> {
        Self::capture_with_control(false)
    }

    fn capture_with_control(trial_control: bool) -> Result<Self> {
        require(
            nix::unistd::geteuid().as_raw() == 1000,
            "FIXTURE_REQUIRES_UID_1000",
        )?;
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).map_err(|_| DeploymentError::new("FIXTURE_RANDOM"))?;
        let suffix = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        // The pathname of the updater's Unix socket includes the installation root.
        let root = if trial_control {
            Path::new("/tmp").join(format!("rv-{suffix}"))
        } else {
            std::env::temp_dir().join(format!("reverie-deployment-fixture-{suffix}"))
        };
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        for name in ["data", "home", "data/console"] {
            fs::create_dir(root.join(name))?;
        }
        if trial_control {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(root.join(TRIAL_CONTROL.0))?;
        }
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let name = format!("reverie-native-fixture-{suffix}");
        crate::installation::exclusive_json(
            &root.join("fixture-owner.json"),
            &json!({"fixture":suffix,"name":name}),
        )?;
        crate::installation::exclusive_json(
            &root.join("deployment.json"),
            &json!({"version":1,"containerName":name,"port":port,"websiteRuntime":"default"}),
        )?;
        fs::write(
            root.join("data/console/unknown-binary-extension"),
            [0, 255, 42, 0, 128],
        )?;
        fs::write(
            root.join("data/console/unicode-marker"),
            "retained café \u{2603}\0\n",
        )?;
        eprintln!("owned deployment fixture preserved at {}", root.display());
        let names = BTreeSet::from([format!("/{name}")]);
        Ok(Self {
            root,
            name,
            port,
            engine: Engine::new(Path::new("/var/run/docker.sock"))?,
            ids: Vec::new(),
            names,
            trial_control,
        })
    }
    fn create_old(&mut self, image: &str, native_source: bool) -> Result<()> {
        let previous = self.engine.image(image)?;
        require(previous["Id"] == image, "FIXTURE_IMAGE_CHANGED")?;
        let body = self.body(&previous, native_source)?;
        let created = self.engine.json(
            "POST",
            &format!("/containers/create?name={}", self.name),
            Some(&body),
        )?;
        let id = crate::model::cid(crate::model::string(&created, "Id")?)?.to_owned();
        self.ids.push(id.clone());
        self.persist("old-created", &json!({"id":id}))?;
        let actual = self.engine.container(&id)?;
        require(
            model::uses_front(&actual["Config"])? == native_source,
            "FIXTURE_SOURCE_MODE_CHANGED",
        )?;
        require(
            actual["HostConfig"]["CpusetCpus"] == body["HostConfig"]["CpusetCpus"],
            "FIXTURE_CPU_AFFINITY_CHANGED",
        )?;
        self.engine.start(&id)
    }

    fn seed_synthetic_chat(&self) -> Result<()> {
        let Some(path) = std::env::var_os("REVERIE_DEPLOYMENT_TEST_SYNTHETIC_CHAT") else {
            return Ok(());
        };
        let path = PathBuf::from(path);
        crate::installation::private(&path, false)?;
        let mut source = fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(path)?;
        let mut header = [0; 16];
        source.read_exact(&mut header)?;
        require(
            &header == b"SQLite format 3\0",
            "FIXTURE_SYNTHETIC_CHAT_INVALID",
        )?;
        source.rewind()?;
        let mut target = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(self.root.join("data/console/chat.db"))?;
        let bytes = std::io::copy(&mut source, &mut target)?;
        target.sync_all()?;
        self.persist("synthetic-chat", &json!({ "bytes": bytes }))
    }
    fn body(&self, image: &Value, native_source: bool) -> Result<Value> {
        let affinity = driver_cpu_affinity()?;
        let mut env = BTreeMap::new();
        for entry in image["Config"]["Env"]
            .as_array()
            .ok_or_else(|| DeploymentError::new("FIXTURE_ENV"))?
        {
            let entry = entry
                .as_str()
                .ok_or_else(|| DeploymentError::new("FIXTURE_ENV"))?;
            let (key, _) = entry
                .split_once('=')
                .ok_or_else(|| DeploymentError::new("FIXTURE_ENV"))?;
            env.insert(key.to_owned(), entry.to_owned());
        }
        for &(key, value) in FIXTURE_ENV {
            env.insert(key.into(), format!("{key}={value}"));
        }
        env.insert(
            "REVERIE_PASSWORD".into(),
            "REVERIE_PASSWORD=owned-fixture-not-a-live-secret".into(),
        );
        let boxed = env.values().any(|entry| entry == BOXED_BACKEND);
        if boxed {
            require(
                !env.contains_key("REVERIE_WORKER_SOCKET")
                    && !env.contains_key("REVERIE_WORKER_VIEWER_SOCKET"),
                "FIXTURE_BOXED_WORKER_SOCKET",
            )?;
        } else {
            env.insert("REVERIE_WORKER_SOCKET".into(), FIXTURE_WORKER_SOCKET.into());
        }
        let memory = if boxed { 1_u64 << 30 } else { 512_u64 << 20 };
        for key in ["REVERIE_FRONT_CHILD", "REVERIE_NATIVE_FRONT_BIN"] {
            require(!env.contains_key(key), "FIXTURE_OLD_SELECTS_FRONT")?;
        }
        model::uses_front(&image["Config"])?;
        if native_source {
            // This test models an existing deployment's explicit selection even
            // when its original image predates the default native-front flag.
            env.insert(
                "REVERIE_NATIVE_FRONT".into(),
                "REVERIE_NATIVE_FRONT=1".into(),
            );
        } else {
            require(
                !env.contains_key("REVERIE_NATIVE_FRONT"),
                "FIXTURE_OLD_SELECTS_FRONT",
            )?;
        }
        let mounts = self.bind_grants().map(|(source,target)|json!({
            "Type":"bind","Source":self.root.join(source),"Target":target,"ReadOnly":false,"BindOptions":{"CreateMountpoint":false}
        })).collect::<Vec<_>>();
        Ok(
            json!({"Image":image["Id"],"User":"1000:100","Env":env.into_values().collect::<Vec<_>>(),
            "Entrypoint":image["Config"]["Entrypoint"],"Cmd":image["Config"]["Cmd"],
            "ExposedPorts":{"3000/tcp":{}},"HostConfig":{"Mounts":mounts,"NetworkMode":"bridge","AutoRemove":false,
                "Init":true,"Memory":memory,"MemorySwap":memory,"PidsLimit":256,"CpusetCpus":affinity,
                "PortBindings":{"3000/tcp":[{"HostIp":"127.0.0.1","HostPort":self.port.to_string()}]}}}),
        )
    }
    fn bind_grants(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        FIXTURE_BINDS
            .into_iter()
            .chain(self.trial_control.then_some(TRIAL_CONTROL))
    }
    fn persist(&self, phase: &str, value: &Value) -> Result<()> {
        crate::installation::exclusive_json(&self.root.join(format!("fixture-{phase}.json")), value)
    }
    fn run(&mut self, candidate: &str) -> Result<()> {
        let mut service = DeploymentService::capture(&self.root)?;
        let result = self.run_service(&service, candidate);
        DeploymentError::finalized(result, service.close())
    }
    fn run_service(&mut self, service: &DeploymentService, candidate: &str) -> Result<()> {
        let operation = self.apply_candidate(service, candidate, "")?;
        self.return_operation(service, &operation, "")
    }
    fn apply_candidate(
        &mut self,
        service: &DeploymentService,
        candidate: &str,
        receipts: &str,
    ) -> Result<String> {
        let operation =
            self.prepare_candidate(service, candidate, receipts, DeploymentProfile::Ordinary)?;
        let applied = service.apply(&operation)?;
        self.record_applied(receipts, &applied)?;
        Ok(operation)
    }
    fn prepare_candidate(
        &mut self,
        service: &DeploymentService,
        candidate: &str,
        receipts: &str,
        profile: DeploymentProfile,
    ) -> Result<String> {
        let selected = self.engine.container(&self.name)?;
        let old = model::cid(model::string(&selected, "Id")?)?.to_owned();
        require(self.ids.contains(&old), "FIXTURE_SOURCE_NOT_OWNED")?;
        service.await_ready(&old, model::uses_front(&selected["Config"])?)?;
        let preview = match profile {
            DeploymentProfile::Ordinary => service.preview(candidate)?,
            DeploymentProfile::ProtectedWebsite => {
                service.preview_preserving_networks(candidate, profile)?
            }
        };
        let prefix = self.name.chars().take(24).collect::<String>();
        for phase in ["candidate", "before-front", "failed-front"] {
            self.names
                .insert(format!("/{prefix}-{phase}-{}", &preview.operation[..16]));
        }
        self.persist(
            &format!("{receipts}preview"),
            &serde_json::to_value(&preview)?,
        )?;
        let prepared = service.prepare(&preview.operation)?;
        let id = prepared
            .candidate_id
            .clone()
            .ok_or_else(|| DeploymentError::new("FIXTURE_CANDIDATE_MISSING"))?;
        self.ids.push(id);
        self.candidate_is_isolated()?;
        self.persist(
            &format!("{receipts}prepared"),
            &serde_json::to_value(&prepared)?,
        )?;
        require(prepared.stage == "PREPARED", "FIXTURE_PREPARE_UNCONFIRMED")?;
        Ok(preview.operation)
    }
    fn record_applied(&self, receipts: &str, applied: &DeploymentStatus) -> Result<()> {
        self.persist(
            &format!("{receipts}applied"),
            &serde_json::to_value(applied)?,
        )?;
        require(applied.stage == "HYBRID_READY", "FIXTURE_APPLY_UNCONFIRMED")?;
        self.unchanged()
    }
    fn run_live_backup(&mut self, candidate: &str, rehearsal: &Path) -> Result<()> {
        let mut service = DeploymentService::capture(&self.root)?;
        let result = self.rehearse_live_backup(&mut service, candidate, rehearsal);
        DeploymentError::finalized(result, service.close())
    }
    fn rehearse_live_backup(
        &mut self,
        service: &mut DeploymentService,
        candidate: &str,
        rehearsal: &Path,
    ) -> Result<()> {
        let operation = self.prepare_live_backup(service, candidate, rehearsal)?;
        let applied = self.apply_protected_backup(service, &operation, rehearsal)?;
        self.record_cutover_timing(&operation)?;
        self.record_applied("", &applied)?;
        Self::check_live_backup(rehearsal, &applied)?;
        self.return_operation(service, &operation, "")
    }

    fn prepare_live_backup(
        &mut self,
        service: &DeploymentService,
        candidate: &str,
        rehearsal: &Path,
    ) -> Result<String> {
        let selected = self.engine.container(&self.name)?;
        let old = model::cid(model::string(&selected, "Id")?)?;
        require(
            self.ids.iter().any(|id| id == old),
            "FIXTURE_SOURCE_NOT_OWNED",
        )?;
        let wait = Instant::now();
        service.await_ready(old, true)?;
        self.persist(
            "initial-readiness",
            &json!({ "waitMs": wait.elapsed().as_millis() }),
        )?;
        let storage =
            service.check_live_backup_storage(rehearsal, LiveArchivePlacement::RehearsalDisk)?;
        self.persist("storage", &storage)?;
        require(
            storage["sufficient"] == true,
            "FIXTURE_BACKUP_STORAGE_INSUFFICIENT",
        )?;
        self.prepare_candidate(service, candidate, "", DeploymentProfile::ProtectedWebsite)
    }

    fn check_live_backup(rehearsal: &Path, applied: &DeploymentStatus) -> Result<()> {
        require(
            applied.backup_verified == Some(true),
            "FIXTURE_LIVE_BACKUP_UNVERIFIED",
        )?;
        for name in ["base.tar", "delta.tar", "removed"] {
            let archived = fs::symlink_metadata(rehearsal.join("snapshot").join(name))?;
            require(
                archived.is_file() && archived.permissions().mode() & 0o777 == 0o600,
                "FIXTURE_SELECTED_ARCHIVE_UNVERIFIED",
            )?;
        }
        Self::check_markers(&rehearsal.join("rehearsal"))
    }

    fn rehearse_employee_trial_refusal(
        &mut self,
        service: &mut DeploymentService,
        image: &str,
        rehearsal: &Path,
    ) -> Result<()> {
        let original = self.engine.container(&self.name)?;
        let previous = model::string(&original, "Image")?;
        let labels = &self.engine.image(image)?["Config"]["Labels"];
        require(
            labels[model::EMPLOYEE_TRIAL_LABEL] == "1"
                && labels["org.reverie.website.compatible-rollback"] == format!("v1:{previous}"),
            "FIXTURE_EMPLOYEE_TRIAL_PAIR_REQUIRED",
        )?;
        let id = self.prepare_live_backup(service, image, rehearsal)?;
        let failed = self.apply_protected_backup(service, &id, rehearsal);
        require(failed.is_err(), "FIXTURE_EMPLOYEE_TRIAL_BYPASSED")?;
        let candidate = self.ids.last().expect("prepared fixture candidate");
        let returned = service.status(&id)?;
        let live = self.engine.container(&self.name)?;
        require(
            returned.stage == "RESTORED"
                && returned
                    .automatic_restore
                    .as_ref()
                    .is_some_and(|receipt| receipt["outcome"] == "RESTORED")
                && live["Id"] == original["Id"]
                && live["Image"] == original["Image"]
                && live["State"]["Running"] == true
                && self.engine.container(candidate)?["State"]["Running"] == false,
            "FIXTURE_EMPLOYEE_TRIAL_RETURN_UNCONFIRMED",
        )?;
        Self::check_live_backup(rehearsal, &returned)?;
        self.unchanged()?;
        self.record_employee_trial_refusal(&id, candidate, &returned)
    }

    fn record_employee_trial_refusal(
        &self,
        id: &str,
        candidate: &str,
        returned: &DeploymentStatus,
    ) -> Result<()> {
        let operation = self.operation(id)?;
        require(
            operation.record_present("started")?
                && operation.record_present("compatible-trial-stopped")?
                && !operation.record_present(model::EMPLOYEE_TRIAL_OBSERVED)?
                && !operation.record_present("ready")?,
            "FIXTURE_EMPLOYEE_TRIAL_REFUSAL_RECEIPTS",
        )?;
        // Confirm that the actual candidate refused this trial, independently of
        // the controller's observation that the website became unavailable.
        require(
            self.engine.errors(candidate)?.contains(
                "Startup employee canary requires an idle employee with no open plan move",
            ),
            "FIXTURE_EMPLOYEE_TRIAL_REFUSAL_UNPROVEN",
        )?;
        let elapsed = receipt_interval(&operation, "stop-attempt.json", "restored.json")?;
        self.persist(
            "employee-trial-refused",
            &json!({"stopToRestoreMs":elapsed.as_millis(),"status":returned}),
        )?;
        require(
            !elapsed.is_zero() && elapsed < Duration::from_secs(u64::from(CUTOVER_SECONDS)),
            "FIXTURE_EMPLOYEE_TRIAL_RECOVERY_EXCEEDED",
        )
    }

    fn apply_protected_backup(
        &self,
        service: &mut DeploymentService,
        operation: &str,
        rehearsal: &Path,
    ) -> Result<DeploymentStatus> {
        let Some(tool) = std::env::var_os("REVERIE_DEPLOYMENT_TEST_PACKAGED_APPLY") else {
            return service.apply_with_live_archive(
                operation,
                rehearsal,
                NonZeroU32::new(CUTOVER_SECONDS),
                LiveArchivePlacement::RehearsalDisk,
            );
        };
        let tool = fs::canonicalize(tool)?;
        let metadata = fs::metadata(&tool)?;
        require(
            tool.starts_with("/nix/store")
                && tool
                    .file_name()
                    .is_some_and(|name| name == "reverie-deployment")
                && metadata.is_file()
                && metadata.uid() == 0
                && metadata.mode() & 0o222 == 0,
            "FIXTURE_PACKAGED_APPLY_TOOL",
        )?;
        // The packaged process takes the installation lock for the same prepared operation.
        service.close()?;
        let output = Command::new(tool)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("TMPDIR", &self.root)
            .arg("--root")
            .arg(&self.root)
            .args(["apply", operation, "--live-backup", "--rehearsal-root"])
            .arg(rehearsal)
            .args(["--archive-on-rehearsal-disk", "--cutover-budget-seconds"])
            .arg(CUTOVER_SECONDS.to_string())
            .output();
        *service = DeploymentService::capture(&self.root)?;
        let output = output?;
        let mut reply: Value = serde_json::from_slice(&output.stdout)?;
        self.persist("packaged-apply", &reply)?;
        if !output.status.success() || reply["success"] != true {
            return Err(DeploymentError::new("FIXTURE_PACKAGED_APPLY_FAILED").with_detail(reply));
        }
        let applied: DeploymentStatus = serde_json::from_value(reply["data"].take())?;
        require(
            applied.operation == operation,
            "FIXTURE_PACKAGED_APPLY_OPERATION",
        )?;
        Ok(applied)
    }

    fn record_cutover_timing(&self, operation: &str) -> Result<()> {
        let elapsed = receipt_interval(
            &self.operation(operation)?,
            "stop-attempt.json",
            "ready.json",
        )?;
        self.persist(
            "cutover-timing",
            &json!({ "stopToReadyMs": elapsed.as_millis() }),
        )
    }
    fn operation(&self, id: &str) -> Result<crate::operation::Operation> {
        crate::operation::Operation::open(&self.root.join("runtime/update-state"), id)
    }
    fn return_operation(
        &self,
        service: &DeploymentService,
        operation: &str,
        receipts: &str,
    ) -> Result<()> {
        let wait = Instant::now();
        let returned = service.rollback(operation)?;
        self.persist(
            &format!("{receipts}returned"),
            &serde_json::to_value(&returned)?,
        )?;
        require(returned.stage == "RESTORED", "FIXTURE_RETURN_UNCONFIRMED")?;
        require(
            service.status(operation)?.stage == "RESTORED",
            "FIXTURE_RETURN_STATUS_UNCONFIRMED",
        )?;
        self.persist(
            &format!("{receipts}return-timing"),
            &json!({ "rollbackMs": wait.elapsed().as_millis() }),
        )?;
        self.unchanged()
    }
    fn run_repeated(&mut self, candidate: &str) -> Result<()> {
        let mut service = DeploymentService::capture(&self.root)?;
        let result = self.run_repeated_service(&service, candidate);
        DeploymentError::finalized(result, service.close())
    }
    fn run_repeated_service(&mut self, service: &DeploymentService, candidate: &str) -> Result<()> {
        let first = self.apply_candidate(service, candidate, "")?;
        let second = self.apply_candidate(service, candidate, "second-")?;
        require(
            service.status(&first)?.stage == "SUPERSEDED",
            "FIXTURE_PREDECESSOR_STILL_READY",
        )?;
        match service.rollback(&first) {
            Err(error)
                if error.code() == "DEPLOYMENT_CLAIM_SUPERSEDED_OR_UNCONFIRMED"
                    && error.finalization_code().is_none() => {}
            Err(error) => return Err(error),
            Ok(_) => return Err(DeploymentError::new("FIXTURE_OLD_ROLLBACK_ACCEPTED")),
        }
        require(
            service.status(&first)?.stage == "SUPERSEDED",
            "FIXTURE_PREDECESSOR_CHANGED",
        )?;
        self.persist(
            "superseded",
            &json!({"first":first,"second":second,"oldRollbackRefused":true}),
        )?;
        self.return_operation(service, &second, "second-")
    }
    fn unchanged(&self) -> Result<()> {
        Self::check_markers(&self.root.join("data"))
    }
    fn check_markers(data: &Path) -> Result<()> {
        require(
            fs::read(data.join("console/unknown-binary-extension"))? == [0, 255, 42, 0, 128],
            "FIXTURE_BINARY_CHANGED",
        )?;
        require(
            fs::read(data.join("console/unicode-marker"))?
                == "retained café \u{2603}\0\n".as_bytes(),
            "FIXTURE_UNICODE_CHANGED",
        )
    }
    fn candidate_is_isolated(&self) -> Result<()> {
        let current = self
            .engine
            .container(self.ids.last().expect("adopted candidate"))?;
        let env = current["Config"]["Env"]
            .as_array()
            .ok_or_else(|| DeploymentError::new("FIXTURE_ENV"))?;
        for &(key, value) in FIXTURE_ENV {
            require(
                env.contains(&json!(format!("{key}={value}"))),
                "FIXTURE_CANDIDATE_ESCAPES_ISOLATION",
            )?;
        }
        let boxed = env.contains(&json!(BOXED_BACKEND));
        require(
            if boxed {
                !env.iter().filter_map(Value::as_str).any(|entry| {
                    entry.starts_with("REVERIE_WORKER_SOCKET=")
                        || entry.starts_with("REVERIE_WORKER_VIEWER_SOCKET=")
                })
            } else {
                env.contains(&json!(FIXTURE_WORKER_SOCKET))
            },
            "FIXTURE_CANDIDATE_WORKER_SOCKET",
        )?;
        self.check_isolated_binds(&current)?;
        require(
            current["Config"]["User"] == "1000:100",
            "FIXTURE_CANDIDATE_USER_CHANGED",
        )
    }
    fn check_isolated_binds(&self, current: &Value) -> Result<()> {
        let rows = current["Mounts"]
            .as_array()
            .ok_or_else(|| DeploymentError::new("FIXTURE_CANDIDATE_MOUNTS_MISSING"))?;
        let binds: Vec<_> = rows.iter().filter(|row| row["Type"] == "bind").collect();
        require(
            binds.len() == self.bind_grants().count()
                && self.bind_grants().all(|(source, destination)| {
                    binds.iter().any(|row| {
                        row["Source"] == json!(self.root.join(source))
                            && row["Destination"].as_str() == Some(destination)
                    })
                }),
            "FIXTURE_CANDIDATE_ESCAPES_BINDS",
        )
    }
    fn stop_owned(&self) -> Result<()> {
        let mut result = Ok(());
        for id in &self.ids {
            let stopped = self.stop_one(id);
            result = DeploymentError::finalized(result, stopped);
        }
        result
    }
    fn stop_one(&self, id: &str) -> Result<()> {
        let current = self.engine.container(id)?;
        require(current["Id"] == id, "FIXTURE_ID_CHANGED")?;
        let name = crate::model::string(&current, "Name")?;
        require(self.names.contains(name), "FIXTURE_NAME_CHANGED")?;
        if current["State"]["Running"] == true {
            self.engine.stop(id)?;
        }
        require(
            self.engine.container(id)?["State"]["Running"] == false,
            "FIXTURE_STOP_UNCONFIRMED",
        )
    }
}

fn receipt_interval(
    operation: &crate::operation::Operation,
    from: &str,
    to: &str,
) -> Result<Duration> {
    let changed = |name| fs::metadata(operation.directory.join(name))?.modified();
    changed(to)?
        .duration_since(changed(from)?)
        .map_err(|_| DeploymentError::new("FIXTURE_RECEIPT_CLOCK_CHANGED"))
}

fn driver_cpu_affinity() -> Result<String> {
    let bytes = crate::installation::read_bounded(Path::new("/proc/self/status"), 64 * 1024)?;
    let status = std::str::from_utf8(&bytes)
        .map_err(|_| DeploymentError::new("FIXTURE_CPU_AFFINITY_UNKNOWN"))?;
    affinity_from_status(status)
}
fn affinity_from_status(status: &str) -> Result<String> {
    let mut fields = status
        .lines()
        .filter_map(|line| line.strip_prefix("Cpus_allowed_list:"));
    let affinity = fields
        .next()
        .map(str::trim)
        .ok_or_else(|| DeploymentError::new("FIXTURE_CPU_AFFINITY_UNKNOWN"))?;
    require(
        !affinity.is_empty()
            && fields.next().is_none()
            && affinity
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b',' | b'-'))
            && affinity.split(',').all(valid_cpu_range),
        "FIXTURE_CPU_AFFINITY_UNKNOWN",
    )?;
    Ok(affinity.to_owned())
}
fn valid_cpu_range(range: &str) -> bool {
    match range.split_once('-') {
        Some((first, last)) => first
            .parse::<u32>()
            .ok()
            .zip(last.parse::<u32>().ok())
            .is_some_and(|(first, last)| first <= last),
        None => range.parse::<u32>().is_ok(),
    }
}

#[test]
fn fixture_cpu_affinity_preserves_the_kernel_list_without_host_specific_limits() {
    for cpus in ["0", "0-7", "2,4-6,9", "0-191", "256-511"] {
        let status = format!(
            "Name:\tfixture\nCpus_allowed:\tff\nCpus_allowed_list:\t{cpus}\nMems_allowed_list:\t0\n"
        );
        assert_eq!(affinity_from_status(&status).unwrap(), cpus);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn fixture_cpu_affinity_reads_actual_proc_status_despite_zero_size() {
    let metadata = fs::metadata("/proc/self/status").unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.len(), 0, "proc reports no declared content length");
    assert!(!driver_cpu_affinity().unwrap().is_empty());
}

#[test]
fn fixture_cpu_affinity_refuses_missing_duplicate_and_malformed_kernel_values() {
    for cpus in [
        "",
        " ",
        "-",
        ",",
        "0,",
        ",0",
        "0,,2",
        "-1",
        "3-1",
        "0-1-2",
        "0 -2",
        "1.0",
        "+2",
        "all",
        "0;1",
        "4294967296",
    ] {
        assert!(
            affinity_from_status(&format!("Cpus_allowed_list:\t{cpus}\n")).is_err(),
            "{cpus}"
        );
    }
    assert!(affinity_from_status("Cpus_allowed:\tff\n").is_err());
    assert!(affinity_from_status("Cpus_allowed_list:\t0-7\nCpus_allowed_list:\t0-7\n").is_err());
}
#[test]
#[ignore = "explicit actual Docker qualification with exact old/new image IDs and synthetic owned data"]
fn native_swap_and_return() {
    qualify_swap_and_return(false, false);
}

#[test]
#[ignore = "explicit actual Docker native-to-native update and mode-correct rollback with synthetic owned data"]
fn native_to_native_swap_and_return() {
    qualify_swap_and_return(true, false);
}

#[test]
#[ignore = "explicit actual Docker sequential native updates, original claim handover and checked return"]
fn native_repeated_updates_and_return() {
    qualify_swap_and_return(true, true);
}

#[test]
#[ignore = "explicit protected Docker rehearsal with two exact image IDs and a separate owned backup disk"]
fn protected_live_backup_on_rehearsal_disk_and_return() {
    qualify_protected_cutover(false);
}

#[test]
#[ignore = "explicit packaged Docker rehearsal of automatic return when no employee can be selected"]
fn protected_employee_trial_without_eligible_employee_returns_original_office() {
    qualify_protected_cutover(true);
}

fn qualify_protected_cutover(employee_trial_refusal: bool) {
    let (old, new) = qualified_images();
    assert_ne!(old, new, "a rehearsal requires two distinct image IDs");
    let parent = std::env::var_os("REVERIE_DEPLOYMENT_TEST_REHEARSAL_PARENT")
        .expect("private fixture rehearsal parent on a separate disk");
    let mut fixture = Fixture::capture_with_control(employee_trial_refusal).unwrap();
    let rehearsal = PathBuf::from(parent).join(&fixture.name);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&rehearsal)
        .unwrap();
    assert_ne!(
        fs::metadata(&fixture.root).unwrap().dev(),
        fs::metadata(&rehearsal).unwrap().dev(),
        "the rehearsal and fixture console must use separate filesystems",
    );
    let result = fixture
        .seed_synthetic_chat()
        .and_then(|()| fixture.create_old(&old, true))
        .and_then(|()| {
            if employee_trial_refusal {
                let mut service = DeploymentService::capture(&fixture.root)?;
                let result =
                    fixture.rehearse_employee_trial_refusal(&mut service, &new, &rehearsal);
                DeploymentError::finalized(result, service.close())
            } else {
                fixture.run_live_backup(&new, &rehearsal)
            }
        });
    let stopped = fixture.stop_owned();
    DeploymentError::finalized(result, stopped).unwrap();
}

fn qualify_swap_and_return(native_source: bool, repeated: bool) {
    let (old, new) = qualified_images();
    let mut fixture = Fixture::capture().unwrap();
    let result = fixture.create_old(&old, native_source).and_then(|()| {
        if repeated {
            fixture.run_repeated(&new)
        } else {
            fixture.run(&new)
        }
    });
    let stopped = fixture.stop_owned();
    DeploymentError::finalized(result, stopped).unwrap();
}

fn qualified_images() -> (String, String) {
    let old = std::env::var("REVERIE_DEPLOYMENT_TEST_OLD_IMAGE")
        .expect("exact owned qualification old image");
    let new = std::env::var("REVERIE_DEPLOYMENT_TEST_NEW_IMAGE")
        .expect("exact owned qualification new image");
    crate::model::image_id(&old).unwrap();
    crate::model::image_id(&new).unwrap();
    (old, new)
}
