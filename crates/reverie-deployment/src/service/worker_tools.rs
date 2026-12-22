//! Before an update is recorded or prepared, the laptop image of the new office is shown to carry the worker tools.
//!
//! A boxed office makes every laptop from the one image its own `/etc/reverie/boxed-runtime.json` names
//! (`workerImageId`). The office starts an agent in a laptop through tmux, which the worker-tools capsule puts under
//! `/opt/reverie-worker-tools`. A laptop image that was built without that capsule makes laptops in which no agent
//! can be started or read, for every employee, and nothing done to such a laptop changes that. An office image that
//! names such a laptop image is therefore refused here, while the old office keeps running:
//!
//! 1. the candidate image's runtime configuration is read out of a container that is created from it and never
//!    started (the Engine's archive read needs a container; nothing of the image runs);
//! 2. the laptop image it names must be on this host and carry the [`TOOLS_LABEL`] the image builder writes when,
//!    and only when, it copied a verified capsule into the image;
//! 3. `tmux -V` is run from that capsule in a throwaway container of the laptop image, with no network, a read-only
//!    root and no capabilities, and must answer.
//!
//! Both containers are removed afterwards whatever happened. An office that is not boxed makes no laptops and is
//! not checked.
use super::*;
use reverie_contracts::boxed_runtime::CONFIGURATION_PATH as CONFIGURATION;
#[cfg(test)]
mod tests;

/// The image label that carries the digest of the worker-tools capsule manifest a laptop image was built with.
pub(super) use reverie_host::office_worker_images::TOOLS_LABEL;
/// The environment setting with which an office makes laptops at all.
const BOXED: &str = "REVERIE_RUNTIME_BACKEND=boxed-docker-v1";
const TMUX: &str = "/opt/reverie-worker-tools/bin/tmux";
/// The locale the office itself gives tmux in a laptop (`DOCKER_PROVIDER_VIEW_PROGRAM`). Without a UTF-8 locale
/// tmux prints "need UTF-8 locale" and exits before it answers anything, whatever the image carries.
const LOCALE: [&str; 3] = [
    "LANG=C.UTF-8",
    "LC_ALL=C.UTF-8",
    "LOCALE_ARCHIVE=/opt/reverie-worker-tools/share/locale/locale-archive",
];
/// `tmux -V` prints one line and exits; this bounds one that hangs.
const WAIT: Duration = Duration::from_secs(60);
/// The laptop image certainly cannot host an agent.
const MISSING: &str = "DEPLOYMENT_WORKER_TOOLS_MISSING";
/// The check could not run to its end; it says nothing about the laptop image either way.
const UNCONFIRMED: &str = "DEPLOYMENT_WORKER_TOOLS_UNCONFIRMED";

/// The Engine calls the check makes.
pub(super) trait ToolsEngine {
    fn image_or_absent(&self, id: &str) -> Result<Option<Value>>;
    fn create_named(&self, name: &str, body: &Value) -> Result<String>;
    fn text_file(&self, id: &str, path: &'static str) -> Result<Option<String>>;
    fn start(&self, id: &str) -> Result<()>;
    fn wait(&self, id: &str, timeout: Duration) -> Result<i64>;
    fn output(&self, id: &str) -> Result<String>;
    fn remove(&self, id: &str) -> Result<()>;
}
impl ToolsEngine for Engine {
    fn image_or_absent(&self, id: &str) -> Result<Option<Value>> {
        Engine::image_or_absent(self, id)
    }
    fn create_named(&self, name: &str, body: &Value) -> Result<String> {
        Engine::create_named(self, name, body)
    }
    fn text_file(&self, id: &str, path: &'static str) -> Result<Option<String>> {
        Engine::text_file(self, id, path)
    }
    fn start(&self, id: &str) -> Result<()> {
        Engine::start(self, id)
    }
    fn wait(&self, id: &str, timeout: Duration) -> Result<i64> {
        Engine::wait(self, id, timeout)
    }
    fn output(&self, id: &str) -> Result<String> {
        Engine::output(self, id)
    }
    fn remove(&self, id: &str) -> Result<()> {
        Engine::remove(self, id)
    }
}

impl DeploymentService {
    /// Refuses a candidate office whose laptop image cannot host an agent. `candidate` is the container the
    /// update would create. Nothing of the running office is read or changed.
    pub(super) fn check_worker_tools(&self, candidate: &Value) -> Result<Value> {
        run(&self.engine, candidate, new_id)
    }
}

/// Whether the container `candidate` describes would run a boxed office, the only kind that makes laptops.
fn boxed(candidate: &Value) -> bool {
    candidate["Env"]
        .as_array()
        .is_some_and(|values| values.iter().any(|value| value == BOXED))
}

/// A container of `image` that exists only to be read from or to run one fixed program: no network, no mounts,
/// no capabilities, never restarted.
fn throwaway(image: &str, entry: &str, arguments: &[&str]) -> Value {
    json!({
        "Image": image,
        "Entrypoint": [entry],
        "Cmd": arguments,
        "Env": LOCALE,
        "WorkingDir": "/",
        "NetworkDisabled": true,
        "Labels": {"org.reverie.deployment.purpose": "worker-tools-check"},
        "HostConfig": {
            "NetworkMode": "none",
            "ReadonlyRootfs": true,
            "CapDrop": ["ALL"],
            "SecurityOpt": ["no-new-privileges"],
            "Memory": 256_u64 << 20,
            "PidsLimit": 64,
            "RestartPolicy": {"Name": "no"},
        },
    })
}

fn refused(code: &'static str, image: Option<&str>, cause: &str) -> DeploymentError {
    DeploymentError::new(code).with_detail(json!({"workerImageId": image, "cause": cause}))
}

/// The laptop image the candidate office is configured with: `None` for an office image without a runtime
/// configuration, which the office itself refuses to start on (the data check reports that).
fn configured_image(
    engine: &impl ToolsEngine,
    office: &str,
    suffix: &str,
) -> Result<Option<String>> {
    let id = engine.create_named(
        &format!("reverie-worker-tools-read-{suffix}"),
        &throwaway(office, "/reverie-never-started", &[]),
    )?;
    let read = engine.text_file(&id, CONFIGURATION);
    // Never started: it holds no data and no network; removing it is not part of the decision.
    let _ = engine.remove(&id);
    let Some(text) = read? else {
        return Ok(None);
    };
    let image = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value["workerImageId"].as_str().map(str::to_owned))
        .filter(|image| model::image_id(image).is_ok())
        .ok_or_else(|| {
            refused(
                UNCONFIRMED,
                None,
                "the new office image's runtime configuration names no laptop image by its sha256 ID",
            )
        })?;
    Ok(Some(image))
}

/// Runs the capsule's tmux in a throwaway container of the laptop image. Its version line is the proof.
fn tmux_answers(engine: &impl ToolsEngine, image: &str, suffix: &str) -> Result<()> {
    let id = engine.create_named(
        &format!("reverie-worker-tools-check-{suffix}"),
        &throwaway(image, TMUX, &["-V"]),
    )?;
    let started = engine.start(&id);
    let finished = match started {
        Ok(()) => engine
            .wait(&id, WAIT)
            .and_then(|code| Ok((code, engine.output(&id)?)))
            .map(Some),
        // The Engine answered that it cannot start the program: the image has no such executable.
        Err(error) if error.code() == "DEPLOYMENT_ENGINE_REFUSED" => Ok(None),
        Err(error) => Err(error),
    };
    let _ = engine.remove(&id);
    match finished? {
        Some((0, output)) if output.starts_with("tmux ") => Ok(()),
        Some((code, _)) => Err(DeploymentError::new(MISSING).with_detail(json!({
            "workerImageId": image,
            "exitCode": code,
            "cause": "the laptop image carries the worker-tools label, and its tmux did not answer when it was run",
        }))),
        None => Err(refused(
            MISSING,
            Some(image),
            "the laptop image carries the worker-tools label, and the container engine could not start its tmux",
        )),
    }
}

/// `suffix` gives a unique name suffix; it is asked only for a boxed office.
pub(super) fn run(
    engine: &impl ToolsEngine,
    candidate: &Value,
    suffix: impl FnOnce() -> Result<String>,
) -> Result<Value> {
    if !boxed(candidate) {
        return Ok(json!({"workerTools": "not-a-boxed-office"}));
    }
    let office = model::string(candidate, "Image")?;
    let suffix = suffix()?;
    let Some(image) = configured_image(engine, office, &suffix)? else {
        return Ok(json!({"workerTools": "no-runtime-configuration"}));
    };
    let Some(inspected) = engine.image_or_absent(&image)? else {
        return Err(refused(
            MISSING,
            Some(&image),
            "the laptop image the new office is configured with is not on this host",
        ));
    };
    let manifest = inspected["Config"]["Labels"][TOOLS_LABEL]
        .as_str()
        .filter(|digest| model::cid(digest).is_ok());
    let Some(manifest) = manifest else {
        return Err(refused(
            MISSING,
            Some(&image),
            "the laptop image was built without the worker tools: it has no org.reverie.worker-tools.manifest label",
        ));
    };
    tmux_answers(engine, &image, &suffix)?;
    Ok(json!({"workerTools": "verified", "workerImageId": image, "toolsManifest": manifest}))
}
