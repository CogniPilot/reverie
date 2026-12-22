use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::provider_launch::state_edit::{self, Change};
use reverie_contracts::provider_launch::{LaunchHistory, LaunchScope, Transport, fingerprint};
use reverie_core::provider_launch::{Acknowledgement, Denial, Publication, WriterCheck};

#[napi]
pub fn office_provider_launch_history(wire: Option<String>) -> Result<String> {
    LaunchHistory::from_json(wire.as_deref())
        .map(LaunchHistory::into_json)
        .map_err(|_| Error::from_reason("Invalid saved provider launch history"))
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
    publication: Publication,
}

#[napi(object)]
pub struct OfficeProviderLaunchEndpoint {
    pub attempt_id: String,
    pub socket: String,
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
