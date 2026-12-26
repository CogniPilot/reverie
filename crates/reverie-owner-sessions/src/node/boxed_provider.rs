//! Node transport for the shared boxed provider observation codec.
use napi::{Error, bindgen_prelude::ClassInstance};
use napi_derive::napi;
use reverie_contracts::boxed_provider::{
    self, ENVIRONMENT, Exit, HookMode, Hooks, Incarnation, Namespace, Observation, OtherWork,
    Probe, ProbeMode,
};
use reverie_core::ids::{ContainerId, NativeOperationId, ProfileSessionId};
use std::path::Path;

#[napi]
pub fn office_boxed_recovery_pending(root: String, session: String) -> bool {
    reverie_store::boxed_recovery::input_held(Path::new(&root), &session)
}

#[napi]
pub fn office_boxed_recovery_adoption(
    root: String,
    session: String,
) -> napi::Result<Option<String>> {
    let session = ProfileSessionId::parse(&session).map_err(|_| invalid())?;
    reverie_store::boxed_recovery::authorized_adoption_offer(Path::new(&root), &session)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_project_boxed_recovery_adoption(
    root: String,
    session: String,
    original: String,
    offer: String,
) -> napi::Result<String> {
    let session = ProfileSessionId::parse(&session).map_err(|_| invalid())?;
    let root = Path::new(&root);
    if reverie_store::boxed_recovery::authorized_adoption_offer(root, &session)
        .map_err(|error| Error::from_reason(error.to_string()))?
        .as_deref()
        != Some(offer.as_str())
    {
        return Err(invalid());
    }
    reverie_store::boxed_recovery::project_adoption(root, &session, &original, &offer)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_boxed_provider_environment() -> Vec<String> {
    ENVIRONMENT
        .iter()
        .flat_map(|value| ["--env", value])
        .map(str::to_owned)
        .collect()
}

#[napi]
pub fn office_boxed_provider_arguments(
    mode: String,
    session: String,
    operation: String,
    hooks: String,
    runtime_namespace: Option<String>,
) -> napi::Result<Vec<String>> {
    let probe = Probe {
        session: ProfileSessionId::parse(&session).map_err(|_| invalid())?,
        operation: NativeOperationId::parse(&operation).map_err(|_| invalid())?,
        hooks: HookMode::parse(&hooks).map_err(|_| invalid())?,
        namespace: Namespace::parse(runtime_namespace.as_deref()).map_err(|_| invalid())?,
    };
    let mode = ProbeMode::parse(&mode).map_err(|_| invalid())?;
    Ok(probe
        .arguments(mode)
        .into_iter()
        .map(str::to_owned)
        .collect())
}

#[napi]
pub fn office_boxed_container_incarnation(wire: String) -> napi::Result<String> {
    Incarnation::decode(&wire)
        .map(|state| state.as_str().to_owned())
        .map_err(|_| invalid())
}

#[napi]
pub struct OfficeBoxedProviderObservation {
    observation: Observation,
}

#[napi(object)]
pub struct BoxedProviderHooks {
    pub kind: String,
    pub generation: Option<String>,
}

#[napi(object)]
pub struct BoxedProviderPane {
    pub pane_id: String,
    pub pane_pid: i32,
    pub pane_start_ticks: String,
    pub hooks: BoxedProviderHooks,
}

#[napi(object)]
pub struct BoxedProviderExit {
    pub status: Option<i32>,
    pub signal: Option<i32>,
    pub lines: Vec<String>,
}

impl From<&Exit> for BoxedProviderExit {
    fn from(exit: &Exit) -> Self {
        Self {
            status: exit.status,
            signal: exit.signal,
            lines: exit.lines.clone(),
        }
    }
}

#[napi]
impl OfficeBoxedProviderObservation {
    #[napi(constructor)]
    pub fn new(wire: String, hooks: String) -> napi::Result<Self> {
        let expected = HookMode::parse(&hooks).map_err(|_| invalid())?;
        Observation::decode(&wire, expected)
            .map(|observation| Self { observation })
            .map_err(|_| invalid())
    }

    #[napi(getter)]
    pub fn kind(&self) -> String {
        match self.observation {
            Observation::NoTools => "no-tools",
            Observation::Absent => "absent",
            Observation::Exited(_) => "exited",
            Observation::Live(_) => "live",
        }
        .to_owned()
    }

    #[napi]
    pub fn same_presence(&self, other: ClassInstance<'_, OfficeBoxedProviderObservation>) -> bool {
        self.observation.same_presence(&other.observation)
    }

    #[napi]
    pub fn decision_arguments(
        &self,
        container: String,
        session: String,
        operation: String,
        runtime_namespace: Option<String>,
    ) -> napi::Result<Option<Vec<String>>> {
        let Observation::Live(pane) = &self.observation else {
            return Ok(None);
        };
        let container = ContainerId::parse(&container).map_err(|_| invalid())?;
        let probe = Probe {
            session: ProfileSessionId::parse(&session).map_err(|_| invalid())?,
            operation: NativeOperationId::parse(&operation).map_err(|_| invalid())?,
            hooks: HookMode::Generation,
            namespace: Namespace::parse(runtime_namespace.as_deref()).map_err(|_| invalid())?,
        };
        Ok(probe.decision_arguments(&container, pane))
    }

    #[napi]
    pub fn pane(&self) -> Option<BoxedProviderPane> {
        let Observation::Live(pane) = &self.observation else {
            return None;
        };
        let (kind, generation) = match &pane.hooks {
            Hooks::None => ("none", None),
            Hooks::Generation(generation) => ("generation", Some(generation.as_str().to_owned())),
        };
        Some(BoxedProviderPane {
            pane_id: pane.id.clone(),
            pane_pid: pane.pid,
            pane_start_ticks: pane.start_ticks.clone(),
            hooks: BoxedProviderHooks {
                kind: kind.to_owned(),
                generation,
            },
        })
    }

    #[napi]
    pub fn exit(&self) -> Option<BoxedProviderExit> {
        match &self.observation {
            Observation::Exited(exit) => Some(exit.into()),
            _ => None,
        }
    }
}

#[napi(object)]
pub struct BoxedLaptopWork {
    pub other_work: bool,
    pub processes: f64,
    pub names: Vec<String>,
    pub agent: bool,
    pub cpu_used_ms: Option<f64>,
}

#[napi]
pub fn office_boxed_laptop_work(wire: String) -> napi::Result<BoxedLaptopWork> {
    let work = OtherWork::decode(&wire).map_err(|_| invalid())?;
    Ok(BoxedLaptopWork {
        other_work: work.processes > 0.0,
        processes: work.processes,
        names: work.names,
        agent: work.agent,
        cpu_used_ms: work.cpu_used_ms,
    })
}

#[napi]
pub fn office_boxed_provider_exit(wire: String) -> napi::Result<Option<BoxedProviderExit>> {
    let exit = Exit::decode(&wire).map_err(|_| invalid())?;
    Ok(exit.as_ref().map(BoxedProviderExit::from))
}

#[napi]
pub fn office_boxed_provider_exit_lines(lines: Vec<String>) -> Vec<String> {
    boxed_provider::exit_lines(lines)
}

#[napi]
pub fn office_redact_boxed_provider_output(line: String) -> String {
    boxed_provider::redact_output(&line)
}

fn invalid() -> Error {
    Error::from_reason("Invalid boxed provider observation")
}
