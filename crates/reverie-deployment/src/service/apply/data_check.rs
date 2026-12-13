//! Before an update stops the office, the new image reads the office's data the way it would start on it.
//!
//! A throwaway container from the candidate image runs `reverie-start --check-data` with the console data mounted
//! read-only, no network, a read-only root and no capabilities. It runs the website's own `reverie check-data`, which
//! parses company.json and the image's runtime configuration with the same code the office starts with. A refusal
//! there refuses the update while the old office keeps running, so data the new version cannot start on never takes
//! the office down. The container is removed afterwards whatever happened. An image built before the check carries
//! no [`OFFERED`] label; its update proceeds as before.
use super::*;
#[cfg(test)]
mod tests;

/// The image label by which a website image says it offers `reverie-start --check-data`.
pub(super) const OFFERED: &str = "org.reverie.website.data-check";
const ENTRY: &str = "/usr/local/bin/reverie-start";
/// The check reads two small files; this bounds a check that hangs.
const WAIT: Duration = Duration::from_secs(180);
const REFUSED: &str = "DEPLOYMENT_DATA_CHECK_REFUSED";
const FAILED: &str = "DEPLOYMENT_DATA_CHECK_FAILED";

/// The Engine calls the check makes.
pub(super) trait CheckEngine {
    fn image(&self, id: &str) -> Result<Value>;
    fn create_named(&self, name: &str, body: &Value) -> Result<String>;
    fn start(&self, id: &str) -> Result<()>;
    fn wait(&self, id: &str, timeout: Duration) -> Result<i64>;
    fn output(&self, id: &str) -> Result<String>;
    fn remove(&self, id: &str) -> Result<()>;
}
impl CheckEngine for Engine {
    fn image(&self, id: &str) -> Result<Value> {
        Engine::image(self, id)
    }
    fn create_named(&self, name: &str, body: &Value) -> Result<String> {
        Engine::create_named(self, name, body)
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
    /// Runs the candidate image's data check. Every refusal happens before anything is stopped.
    pub(super) fn check_candidate_data(&self, operation: &Operation) -> Result<Value> {
        // A plan prepared by an earlier tool was never asked whether its laptop image carries the worker tools.
        self.check_worker_tools(&operation.plan.body)?;
        run(&self.engine, &operation.plan.body, || {
            Ok((self.data_source(operation)?, new_id()?))
        })
    }
}

/// The throwaway container: the candidate's image, user and environment, nothing else of its configuration.
pub(super) fn body(candidate: &Value, data: &Path) -> Result<Value> {
    let data = data
        .to_str()
        .ok_or_else(|| DeploymentError::new("DEPLOYMENT_DATA_BIND_REQUIRED"))?;
    Ok(json!({
        "Image": model::string(candidate, "Image")?,
        "User": candidate["User"],
        "Env": candidate["Env"],
        "Entrypoint": [ENTRY],
        "Cmd": ["--check-data"],
        "WorkingDir": "/",
        "NetworkDisabled": true,
        "Labels": {"org.reverie.deployment.purpose": "data-check"},
        "HostConfig": {
            "Mounts": [{"Type": "bind", "Source": data, "Target": "/instances/default", "ReadOnly": true}],
            "NetworkMode": "none",
            "ReadonlyRootfs": true,
            "CapDrop": ["ALL"],
            "SecurityOpt": ["no-new-privileges"],
            "Tmpfs": {"/tmp": "rw,nosuid,nodev,size=64m"},
            "Memory": 1_u64 << 30,
            "PidsLimit": 256,
            "RestartPolicy": {"Name": "no"},
        },
    }))
}

/// `target` gives the data folder and a unique name suffix; it is asked only when the image offers the check.
pub(super) fn run(
    engine: &impl CheckEngine,
    candidate: &Value,
    target: impl FnOnce() -> Result<(PathBuf, String)>,
) -> Result<Value> {
    let image = model::string(candidate, "Image")?;
    if engine.image(image)?["Config"]["Labels"][OFFERED] != "1" {
        return Ok(json!({"dataCheck": "not-offered-by-image"}));
    }
    let (data, suffix) = target()?;
    let body = body(candidate, &data)?;
    let id = engine.create_named(&format!("reverie-data-check-{suffix}"), &body)?;
    let finished = engine
        .start(&id)
        .and_then(|()| engine.wait(&id, WAIT))
        .and_then(|code| Ok((code, engine.output(&id)?)));
    // A container left behind holds no data and no network; removing it is not part of the decision.
    let _ = engine.remove(&id);
    let (code, output) = finished?;
    decide(code, &output)
}

/// The report the check printed as its last JSON line, if any.
fn report(output: &str) -> Option<Value> {
    output
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find(|value| value["ok"].is_boolean())
}

/// File names and reasons only: never a path or file content.
fn problems(report: &Value) -> Value {
    let rows = report["problems"].as_array().into_iter().flatten().take(16);
    Value::Array(
        rows.map(|problem| {
            let file = problem["file"]
                .as_str()
                .and_then(|path| Path::new(path).file_name())
                .map(|name| name.to_string_lossy().into_owned());
            let reason: String = problem["reason"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(300)
                .collect();
            json!({"file": file, "reason": reason})
        })
        .collect(),
    )
}

/// Why a check ended without its report, in plain words: it says nothing about the data either way.
fn unreported(code: i64) -> &'static str {
    match code {
        137 => {
            "the check was killed, for example by its 1 GiB memory bound; it says nothing about the data"
        }
        125..=127 => {
            "the new image cannot run its check (its entrypoint is missing or cannot be executed)"
        }
        _ => "the check ended without its report; it says nothing about the data",
    }
}

pub(super) fn decide(code: i64, output: &str) -> Result<Value> {
    match report(output) {
        Some(report) if code == 0 && report["ok"] == true => Ok(
            json!({"dataCheck": "passed", "kept": report["kept"].as_array().map_or(0, Vec::len)}),
        ),
        Some(report) => Err(DeploymentError::new(REFUSED)
            .with_detail(json!({"exitCode": code, "problems": problems(&report)}))),
        None => Err(DeploymentError::new(FAILED)
            .with_detail(json!({"exitCode": code, "cause": unreported(code)}))),
    }
}
