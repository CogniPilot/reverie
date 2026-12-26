//! Read one currently selected provider through the installing Office's fixed Docker endpoint.
mod plan_candidate;
mod recovery;
mod wake;
use super::{CancellationToken, EngineBootstrap, EngineError, EngineFault, ReadonlyEngine, Result};
pub use plan_candidate::{CandidateDispatchError, release_plan_candidate};
pub use recovery::{
    BoxedDecision, BoxedDecisionWatch, BoxedExpiredDecision, BoxedProviderRecovery,
    BoxedRecoveryError, BoxedRecoveryScope, BoxedStopIntent, FreshProviderProof, StartProgress,
    StopProgress,
};
use reverie_contracts::{
    boxed_provider::{Incarnation, MountedHome, Observation, PROBE_LABEL, Pane, Probe},
    docker_worker_credential::WorkerBinding,
    js_json::{self, Object, Value},
    worker_image_switch::WorkerImageId,
};
use reverie_core::ids::ContainerId;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    time::Instant,
};
pub use wake::{BoxedWake, GoalRead, WakeResult, WakeScope, WakeStep};

const HOST: &str = "unix:///run/reverie-engine/docker.sock";
const BOUND: usize = 65_536;
const INSPECT: &str = concat!(
    "{\"Id\":{{json .Id}},\"Image\":{{json .Image}},",
    "\"Labels\":{{json .Config.Labels}},\"Mounts\":{{json .Mounts}},",
    "\"Privileged\":{{json .HostConfig.Privileged}},\"State\":{",
    "\"Running\":{{json .State.Running}},\"Paused\":{{json .State.Paused}},",
    "\"Restarting\":{{json .State.Restarting}},\"Dead\":{{json .State.Dead}},",
    "\"Pid\":{{json .State.Pid}},\"Status\":{{json .State.Status}},",
    "\"StartedAt\":{{json .State.StartedAt}},\"FinishedAt\":{{json .State.FinishedAt}},",
    "\"ExitCode\":{{json .State.ExitCode}},\"OOMKilled\":{{json .State.OOMKilled}}}}"
);

/// References from the selected worker record. An observation does not grant
/// admission on its own. The caller retains the selected record and its holds.
pub struct BoxedProviderTarget {
    container: ContainerId,
    employee: String,
    generation: String,
    image: WorkerImageId,
    deployment: String,
    probe: Probe,
    home: MountedHome,
}

impl BoxedProviderTarget {
    pub fn new(
        binding: &WorkerBinding,
        image: WorkerImageId,
        deployment: &str,
        probe: Probe,
        home: MountedHome,
    ) -> Result<Self> {
        if !binding.valid()
            || binding.owner.is_some()
            || binding.session_id != probe.session.as_str()
            || !home.valid()
        {
            return Err(refused());
        }
        let container = ContainerId::parse(&binding.container_id).map_err(|_| refused())?;
        Ok(Self {
            container,
            employee: binding.employee_id.clone(),
            generation: binding.session_generation.to_string(),
            image,
            deployment: deployment.to_owned(),
            probe,
            home,
        })
    }

    fn inspect(&self, wire: &str) -> Result<Incarnation> {
        let row = inspection(wire)?;
        let labels = object(row.get("Labels"))?;
        let expected = [
            ("reverie.boxed.instance", self.deployment.as_str()),
            ("reverie.boxed.employee", &self.employee),
            ("reverie.boxed.session", self.probe.session.as_str()),
            ("reverie.boxed.operation", self.probe.operation.as_str()),
            ("reverie.boxed.generation", &self.generation),
            (PROBE_LABEL, "v1"),
        ];
        if !matches_text(&row, "Id", self.container.as_str())
            || !matches_text(&row, "Image", self.image.as_str())
            || !expected
                .iter()
                .all(|(key, value)| matches_text(labels, key, value))
        {
            return Err(refused());
        }
        self.inspect_mounts(&row)?;
        let state = object(row.get("State"))?;
        if !running(state) {
            return Err(refused());
        }
        Ok(Incarnation::project(state))
    }

    fn inspect_mounts(&self, row: &Object) -> Result<()> {
        let Some(Value::Array(mounts)) = row.get("Mounts") else {
            return Err(refused());
        };
        if row.get("Privileged") != Some(&Value::Bool(false)) || mounts.len() > 128 {
            return Err(refused());
        }
        let mut home_seen = false;
        for mount in mounts {
            let fields = object(Some(mount))?;
            let destination = field(fields, "Destination")?;
            if matches!(
                destination.as_str(),
                "/var/run/docker.sock" | "/run/docker.sock"
            ) || destination.starts_with("/run/reverie-engine")
            {
                return Err(refused());
            }
            if destination != "/home/agent" {
                continue;
            }
            if home_seen || !self.matches_home(fields, &destination)? {
                return Err(refused());
            }
            home_seen = true;
        }
        home_seen.then_some(()).ok_or_else(refused)
    }

    fn matches_home(&self, fields: &Object, destination: &str) -> Result<bool> {
        Ok(self.home.matches(
            &field(fields, "Type")?,
            &field(fields, "Source")?,
            destination,
            fields.get("RW") == Some(&Value::Bool(true)),
        ))
    }
}

#[derive(Eq, PartialEq)]
pub struct LiveBoxedProvider {
    pub container: Incarnation,
    pub pane: Pane,
}

pub struct PackagedBoxedObserver {
    engine: ReadonlyEngine,
}

impl PackagedBoxedObserver {
    /// Capture only the command and environment used by the installed boxed Office.
    pub fn open() -> Result<Self> {
        Ok(Self {
            engine: ReadonlyEngine::new(installed_bootstrap()?),
        })
    }

    pub fn observe(
        &self,
        target: &BoxedProviderTarget,
        deadline: Instant,
        cancellation: &CancellationToken,
        current: impl FnMut() -> bool,
    ) -> Result<LiveBoxedProvider> {
        self.read_during_observation(target, deadline, cancellation, current, |_| ())
            .map(|(provider, ())| provider)
    }

    /// Return data read between the same two provider observations, only after
    /// the second pane and final Engine inspection still match the originals.
    pub fn read_during_observation<T>(
        &self,
        target: &BoxedProviderTarget,
        deadline: Instant,
        cancellation: &CancellationToken,
        current: impl FnMut() -> bool,
        read: impl FnOnce(&Pane) -> T,
    ) -> Result<(LiveBoxedProvider, T)> {
        self.with_provider(target, deadline, cancellation, current, |_, pane| {
            read(pane)
        })
    }

    fn with_provider<T>(
        &self,
        target: &BoxedProviderTarget,
        deadline: Instant,
        cancellation: &CancellationToken,
        current: impl FnMut() -> bool,
        read: impl FnOnce(&Incarnation, &Pane) -> T,
    ) -> Result<(LiveBoxedProvider, T)> {
        observe_read(
            target,
            |read| {
                self.engine
                    .run_fixed(read.arguments(target), deadline, cancellation)
            },
            current,
            read,
        )
    }

    pub fn close(&self, deadline: Instant) -> Result<()> {
        self.engine.close(deadline)
    }
}

fn installed_bootstrap() -> Result<EngineBootstrap> {
    let environment: BTreeMap<_, _> = ["PATH", "HOME"]
        .into_iter()
        .filter_map(|key| std::env::var_os(key).map(|value| (key.into(), value)))
        .collect();
    let directory =
        std::env::current_dir().map_err(|_| EngineError::new(EngineFault::Bootstrap))?;
    EngineBootstrap::from_service(OsStr::new("/bin/docker"), environment, directory)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Read {
    Inspect,
    Pane,
}

impl Read {
    fn arguments(self, target: &BoxedProviderTarget) -> Vec<OsString> {
        let mut args = vec!["--host", HOST];
        match self {
            Self::Inspect => args.extend([
                "container",
                "inspect",
                "--format",
                INSPECT,
                target.container.as_str(),
            ]),
            Self::Pane => args.extend(target.probe.observe_arguments(&target.container)),
        }
        args.into_iter().map(OsString::from).collect()
    }
}

#[cfg(test)]
fn observe(
    target: &BoxedProviderTarget,
    query: impl FnMut(Read) -> Result<String>,
    current: impl FnMut() -> bool,
) -> Result<LiveBoxedProvider> {
    observe_read(target, query, current, |_, _| ()).map(|(provider, ())| provider)
}

fn observe_read<T>(
    target: &BoxedProviderTarget,
    mut query: impl FnMut(Read) -> Result<String>,
    mut current: impl FnMut() -> bool,
    acquire: impl FnOnce(&Incarnation, &Pane) -> T,
) -> Result<(LiveBoxedProvider, T)> {
    let mut read = |observation| {
        if !current() {
            return Err(refused());
        }
        let result = query(observation)?;
        current().then_some(result).ok_or_else(refused)
    };
    let container = target.inspect(&read(Read::Inspect)?)?;
    let first = live_pane(target, read(Read::Pane)?)?;
    if target.inspect(&read(Read::Inspect)?)? != container {
        return Err(refused());
    }
    let data = acquire(&container, &first);
    let pane = live_pane(target, read(Read::Pane)?)?;
    if first != pane || target.inspect(&read(Read::Inspect)?)? != container {
        return Err(refused());
    }
    Ok((LiveBoxedProvider { container, pane }, data))
}

fn live_pane(target: &BoxedProviderTarget, wire: String) -> Result<Pane> {
    match Observation::decode(&wire, target.probe.hooks) {
        Ok(Observation::Live(pane)) => Ok(pane),
        _ => Err(refused()),
    }
}

fn inspection(wire: &str) -> Result<Object> {
    if wire.len() > BOUND {
        return Err(refused());
    }
    match js_json::parse_unique(wire, 16) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err(refused()),
    }
}

fn object(value: Option<&Value>) -> Result<&Object> {
    match value {
        Some(Value::Object(value)) => Ok(value),
        _ => Err(refused()),
    }
}

fn matches_text(object: &Object, key: &str, expected: &str) -> bool {
    matches!(object.get(key), Some(Value::String(units)) if units.iter().copied().eq(expected.encode_utf16()))
}

fn field(object: &Object, key: &str) -> Result<String> {
    let Some(Value::String(units)) = object.get(key) else {
        return Err(refused());
    };
    String::from_utf16(units).map_err(|_| refused())
}

fn running(state: &Object) -> bool {
    matches_text(state, "Status", "running")
        && state.get("Running") == Some(&Value::Bool(true))
        && ["Paused", "Restarting", "Dead"]
            .iter()
            .all(|flag| state.get(flag) == Some(&Value::Bool(false)))
        && matches!(state.get("Pid"), Some(Value::Number(pid)) if *pid > 0.0 && *pid <= f64::from(i32::MAX) && pid.fract() == 0.0)
        && matches!(state.get("StartedAt"), Some(Value::String(at)) if !at.is_empty())
}

fn refused() -> EngineError {
    EngineError::new(EngineFault::Identity)
}

#[cfg(test)]
mod tests;
