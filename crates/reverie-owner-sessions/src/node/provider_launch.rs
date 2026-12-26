use super::worker_execution::{self, OfficeWorkerSettings};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::provider_launch::direct_pty::{
    DirectPtyRecipe, DirectPtyRecipeError, EnvironmentOverride,
};
use reverie_contracts::provider_launch::state_edit::{self, Change};
use reverie_contracts::provider_launch::{LaunchHistory, LaunchScope, Transport, fingerprint};
use reverie_contracts::worker_launch::office_command::RecordedLaunch;
use reverie_core::provider_launch::{
    Acknowledgement, Denial, DirectPtyReservation, Publication, WriterCheck,
};
#[cfg(target_os = "linux")]
use reverie_host::terminal_pty::DirectPtyLaunch;

#[napi]
pub fn office_provider_launch_history_match(
    wire: Option<String>,
    id: Utf16String,
    expected: Option<String>,
) -> Result<Option<bool>> {
    let history = LaunchHistory::from_json(wire.as_deref())
        .map_err(|_| Error::from_reason("Invalid saved provider launch history"))?;
    Ok(history
        .observed()
        .then(|| history.row_json(id.as_ref()) == expected))
}

#[napi]
#[derive(Default)]
pub struct OfficeProviderLaunchHistory(LaunchHistory);

#[napi(object, object_from_js = false)]
pub struct OfficeObservedLaunchRow {
    pub id: Utf16String,
    pub wire: String,
}

#[napi]
impl OfficeProviderLaunchHistory {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn observed(&self) -> bool {
        self.0.observed()
    }

    #[napi]
    pub fn hold(&mut self) {
        self.0.hold();
    }

    #[napi]
    pub fn contains(&self, id: Utf16String) -> bool {
        self.0.contains(id.as_ref())
    }

    #[napi]
    pub fn set_row(&mut self, id: Utf16String, wire: String) -> Result<()> {
        self.0
            .set_row(id.to_vec(), &wire)
            .map_err(|_| Error::from_reason("Invalid provider launch intent"))
    }

    #[napi]
    pub fn remove_row(&mut self, id: Utf16String) {
        self.0.remove_row(id.as_ref());
    }

    #[napi]
    pub fn observe_saved(
        &mut self,
        wire: Option<String>,
        backup: bool,
    ) -> Vec<OfficeObservedLaunchRow> {
        self.0
            .observe_saved(wire.as_deref(), backup)
            .into_iter()
            .map(|(id, wire)| OfficeObservedLaunchRow {
                id: Utf16String::from(id),
                wire,
            })
            .collect()
    }

    #[napi]
    pub fn snapshot(&self) -> String {
        self.0.clone().into_json()
    }
}

#[napi(object)]
pub struct OfficeProviderStateChange {
    pub session_id: Utf16String,
    pub kind: String,
    pub previous: Option<String>,
    pub next: Option<String>,
    pub snapshot: Option<String>,
}

#[napi]
pub fn office_project_provider_state(
    base: String,
    edit: OfficeProviderStateChange,
) -> Result<String> {
    let change = match (
        edit.kind.as_str(),
        edit.next.as_deref(),
        edit.snapshot.as_deref(),
    ) {
        ("launch", Some(intent), Some(snapshot)) => Change::Launch { intent, snapshot },
        ("retire-unused", restore, None) => Change::RetireUnused { restore },
        ("retire-stopped", None, Some(snapshot)) => Change::RetireStopped { snapshot },
        _ => return Err(Error::from_reason("Invalid provider state edit")),
    };
    state_edit::project(
        &base,
        edit.session_id.as_ref(),
        edit.previous.as_deref(),
        change,
    )
    .map_err(|_| Error::from_reason("Original provider state could not be projected"))
}

#[napi]
pub struct OfficeProviderLaunch {
    scope: LaunchScope,
    attempt: String,
    pub(super) publication: Publication,
}

#[napi]
pub struct OfficeDirectPtyDispatch {
    reservation: DirectPtyReservation,
    #[cfg(target_os = "linux")]
    pub(super) launch: Option<DirectPtyLaunch>,
}

impl OfficeProviderLaunch {
    pub(super) fn take_reserved_direct_pty(
        &mut self,
        wire: &str,
        dispatch: &OfficeDirectPtyDispatch,
    ) -> Result<()> {
        self.publication
            .take_reserved_direct_pty(fingerprint(wire), &dispatch.reservation)
            .map_err(deny)
    }
}

#[cfg(target_os = "linux")]
impl OfficeProviderLaunch {
    pub(super) fn take_direct_pty(&mut self, wire: &str) -> Result<()> {
        self.publication
            .take_direct_pty(fingerprint(wire))
            .map_err(deny)
    }
}

#[cfg(not(target_os = "linux"))]
#[napi]
impl OfficeProviderLaunch {
    #[napi]
    pub fn consume_console_direct_pty(
        &mut self,
        wire: String,
        dispatch: &OfficeDirectPtyDispatch,
    ) -> Result<()> {
        self.take_reserved_direct_pty(&wire, dispatch)
    }
}

#[napi(object)]
pub struct OfficeProviderLaunchEndpoint {
    pub attempt_id: String,
    pub socket: String,
}

#[napi(object, object_to_js = false)]
pub struct OfficeDirectPtyEnvironmentOverride {
    pub key: Utf16String,
    pub value: Option<Utf16String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeDirectPtyRecipe {
    pub binary: Utf16String,
    pub args: Vec<Utf16String>,
    pub environment: String,
    pub overrides: Vec<OfficeDirectPtyEnvironmentOverride>,
}

#[napi]
impl OfficeProviderLaunch {
    #[napi(constructor)]
    pub fn new(wire: String) -> Result<Self> {
        let scope = LaunchScope::from_json(&wire)
            .ok_or_else(|| Error::from_reason("Invalid provider launch scope"))?;
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes)
            .map_err(|_| Error::from_reason("Provider launch identity unavailable"))?;
        Ok(Self {
            scope,
            attempt: uuid::Builder::from_random_bytes(bytes)
                .into_uuid()
                .to_string(),
            publication: Publication::default(),
        })
    }

    #[napi]
    pub fn native_endpoint(&self) -> Result<Option<OfficeProviderLaunchEndpoint>> {
        self.publication.check_open().map_err(deny)?;
        if self.scope.transport() != Transport::NativeOrdinary {
            return Ok(None);
        }
        let socket = self
            .scope
            .native_socket()
            .ok_or_else(|| Error::from_reason("Original native launch endpoint is unavailable"))?;
        Ok(Some(OfficeProviderLaunchEndpoint {
            attempt_id: self.attempt.clone(),
            socket: socket.to_owned(),
        }))
    }

    #[napi]
    pub fn direct_pty_execution(
        &self,
        settings: OfficeWorkerSettings,
        recipe: OfficeDirectPtyRecipe,
    ) -> Result<String> {
        let endpoint = self.native_endpoint()?;
        let recorded = endpoint
            .as_ref()
            .map(|endpoint| RecordedLaunch::new(&endpoint.attempt_id, &endpoint.socket))
            .transpose()
            .map_err(worker_execution::refuse)?;
        let recipe = DirectPtyRecipe {
            binary: recipe.binary.to_vec(),
            args: recipe.args.into_iter().map(|arg| arg.to_vec()).collect(),
            environment: &recipe.environment,
            overrides: recipe
                .overrides
                .into_iter()
                .map(|entry| EnvironmentOverride {
                    key: entry.key.to_vec(),
                    value: entry.value.map(|value| value.to_vec()),
                })
                .collect(),
        };
        self.scope
            .direct_pty_execution(
                recipe,
                settings.settings(),
                recorded.as_ref(),
                cfg!(target_os = "linux"),
            )
            .map_err(|error| match error {
                DirectPtyRecipeError::Environment => {
                    Error::from_reason("Invalid direct terminal environment")
                }
                DirectPtyRecipeError::Worker(error) => worker_execution::refuse(error),
            })
    }

    #[napi]
    pub fn matches_retained_socket(&self, configured: String) -> bool {
        self.scope.matches_retained_socket(&configured)
    }

    #[napi]
    pub fn check_open(&self) -> Result<()> {
        self.publication.check_open().map_err(deny)
    }

    #[napi]
    pub fn check_current(&mut self, current: bool) -> Result<()> {
        self.publication.check_current(current).map_err(deny)
    }

    #[napi]
    pub fn check_binding(&mut self, original: bool, wire: String) -> Result<()> {
        self.publication
            .check_binding(original && self.scope.matches_execution(&wire))
            .map_err(deny)
    }

    #[napi]
    pub fn check_prepare(&mut self, original: bool, wire: String) -> Result<()> {
        self.check_binding(original, wire)?;
        self.publication.check_staged().map_err(deny)
    }

    #[napi]
    pub fn prepare(&mut self, original: bool, wire: String) -> Result<String> {
        self.publication
            .check_binding(original && self.scope.matches_execution(&wire))
            .map_err(deny)?;
        let recipe = fingerprint(&wire);
        self.publication.prepare(recipe).map_err(deny)?;
        Ok(self.scope.intent(&self.attempt, &recipe))
    }

    #[napi]
    pub fn admit_writer(&mut self, original: bool, current: bool) -> Result<()> {
        self.publication
            .admit_writer(original, current)
            .map_err(deny)
    }

    #[napi]
    pub fn acknowledge(&mut self, confirmed: bool) -> Result<()> {
        self.publication.acknowledge(confirmed).map_err(deny)
    }

    #[napi]
    pub fn fail_preparation(&mut self) {
        self.publication.fail_preparation();
    }

    #[napi]
    pub fn check_armed(&self) -> Result<()> {
        self.publication.check_armed().map_err(deny)
    }

    #[napi]
    pub fn claim(&mut self, consumed: bool) -> Result<()> {
        self.publication.claim(consumed).map_err(deny)
    }

    #[napi]
    pub fn require_claimed(&self, wire: String) -> Result<()> {
        self.publication
            .require_claimed(fingerprint(&wire))
            .map_err(deny)
    }

    #[napi]
    pub fn reserve_direct_pty(
        &mut self,
        original: bool,
        wire: String,
    ) -> Result<OfficeDirectPtyDispatch> {
        self.publication
            .check_binding(original && self.scope.matches_direct_pty_execution(&wire))
            .map_err(deny)?;
        #[cfg(target_os = "linux")]
        let launch = super::console_pty::prepare_direct_launch(&wire)?;
        let reservation = self
            .publication
            .reserve_direct_pty(fingerprint(&wire))
            .map_err(deny)?;
        Ok(OfficeDirectPtyDispatch {
            reservation,
            #[cfg(target_os = "linux")]
            launch: Some(launch),
        })
    }

    #[napi]
    pub fn take_mux_dispatch(&mut self, original: bool, wire: String) -> Result<()> {
        self.publication
            .check_binding(original && self.scope.matches_mux_execution(&wire))
            .map_err(deny)?;
        self.publication.take_mux(fingerprint(&wire)).map_err(deny)
    }

    #[napi(getter)]
    pub fn fenced(&self) -> bool {
        self.publication.fenced()
    }

    #[napi(getter)]
    pub fn claimed(&self) -> bool {
        self.publication.claimed()
    }

    #[napi]
    pub fn settle(&mut self, returned: bool) {
        self.publication.settle(returned);
    }

    #[napi]
    pub fn retire_unused(&mut self, acknowledged: bool) -> Result<()> {
        self.publication.retire_unused(acknowledged).map_err(deny)
    }

    #[napi]
    pub fn retire_stopped(&mut self, acknowledged: bool) -> Result<()> {
        self.publication.retire_stopped(acknowledged).map_err(deny)
    }

    #[napi(getter)]
    pub fn retired_stopped(&self) -> bool {
        self.publication.retired_stopped()
    }

    #[napi(getter)]
    pub fn permits_next_local(&self) -> bool {
        self.scope.transport().local() && self.publication.returned()
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeProviderLaunchAcknowledgement {
    acknowledgement: Acknowledgement,
}

#[napi]
impl OfficeProviderLaunchAcknowledgement {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn verify(&mut self, stage: String, current: bool) -> bool {
        let stage = match stage.as_str() {
            "prepare" => WriterCheck::Prepare,
            "claim" => WriterCheck::Claim,
            "unused" => WriterCheck::Unused,
            "retire-unused" => WriterCheck::RetireUnused,
            _ => return false,
        };
        self.acknowledgement.verify(stage, current)
    }
}

fn deny(failure: Denial) -> Error {
    Error::from_reason(failure.message())
}
