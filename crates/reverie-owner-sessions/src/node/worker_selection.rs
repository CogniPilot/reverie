//! Node transport for boxed provider correlation and terminal eligibility.
use napi::bindgen_prelude::Function;
use napi_derive::napi;
use reverie_contracts::docker_worker_selection::{
    self, CompanyWorkers, ExistingProvider, Publication, SelectedWorker, SourceHolds,
    SourceObservation, Terminal,
};

#[napi]
pub fn office_docker_digest(wire: String) -> napi::Result<String> {
    docker_worker_selection::digest(&wire)
        .map_err(|_| napi::Error::from_reason("Invalid Docker continuation data"))
}

#[napi]
pub fn office_has_boxed_publication(employee: String, row: String) -> bool {
    Publication::correlate(&employee, &row).is_some()
}

#[napi(object)]
pub struct OfficeSourceHolds {
    pub recovery_available: bool,
    pub stop_pending: bool,
}

#[napi(object)]
pub struct OfficeSavedWorkerSource {
    pub saved: String,
    pub protocol: String,
}

type Holds<'scope> = Function<'scope, String, Option<OfficeSourceHolds>>;
type Saved<'scope> = Function<'scope, String, Option<OfficeSavedWorkerSource>>;

#[napi]
pub struct OfficeBoxedCompany {
    company: CompanyWorkers,
}

#[napi]
impl OfficeBoxedCompany {
    #[napi(factory)]
    pub fn open(wire: String) -> napi::Result<Self> {
        CompanyWorkers::parse(&wire)
            .map(|company| Self { company })
            .map_err(|_| napi::Error::from_reason("Invalid boxed company selection"))
    }

    #[napi]
    pub fn subject(&self, employee: String, holds: Holds<'_>, saved: Saved<'_>) -> Option<String> {
        serde_json::to_string(&self.company.subject(
            &employee,
            |id| held(&holds, id),
            |id| source(&saved, id),
        )?)
        .ok()
    }

    #[napi]
    pub fn existing_provider(
        &self,
        employee: String,
        expected: Option<String>,
        holds: Holds<'_>,
        saved: Saved<'_>,
    ) -> Option<OfficeExistingBoxedProvider> {
        self.company
            .existing_provider(
                &employee,
                expected.as_deref(),
                |id| held(&holds, id),
                |id| source(&saved, id),
            )
            .map(|provider| OfficeExistingBoxedProvider { provider })
    }
}

fn held(holds: &Holds<'_>, session: &str) -> Option<SourceHolds> {
    let value = holds.call(session.to_owned()).ok().flatten()?;
    Some(SourceHolds {
        recovery_available: value.recovery_available,
        stop_pending: value.stop_pending,
    })
}

fn source(saved: &Saved<'_>, session: &str) -> Option<SourceObservation> {
    let value = saved.call(session.to_owned()).ok().flatten()?;
    Some(SourceObservation {
        saved: value.saved,
        protocol: serde_json::from_str(&value.protocol).ok()?,
    })
}

#[napi]
pub struct OfficeExistingBoxedProvider {
    provider: ExistingProvider,
}

#[napi]
impl OfficeExistingBoxedProvider {
    #[napi]
    pub fn subject(&self) -> napi::Result<String> {
        serde_json::to_string(self.provider.subject())
            .map_err(|_| napi::Error::from_reason("Invalid boxed provider subject"))
    }

    #[napi]
    pub fn selected_worker(&self) -> Option<OfficeSelectedWorker> {
        self.provider
            .selected_worker()
            .map(|worker| OfficeSelectedWorker { worker })
    }

    #[napi]
    pub fn row_index(&self) -> napi::Result<u32> {
        u32::try_from(self.provider.row_index())
            .map_err(|_| napi::Error::from_reason("Invalid boxed provider index"))
    }
}

#[napi(object)]
pub struct OfficeBoxedIdentity {
    pub employee_id: String,
    pub session_id: String,
    pub session_generation: f64,
    pub owner: Option<String>,
    pub container_id: String,
    pub credential_id: String,
}

#[napi(object)]
pub struct OfficeTerminalObservation {
    pub session_id: String,
    pub owner_present: bool,
    pub container_id: Option<String>,
    pub operation_id: Option<String>,
    pub dispatch_held: bool,
    pub continuation_current: bool,
    pub input_held: bool,
    pub pane_exited: bool,
    pub original_preparing: bool,
    pub has_process: bool,
    pub stopped: bool,
}

#[napi]
pub struct OfficeSelectedWorker {
    worker: SelectedWorker,
}

#[napi]
impl OfficeSelectedWorker {
    #[napi]
    pub fn binding(&self) -> OfficeBoxedIdentity {
        let identity = self.worker.binding();
        OfficeBoxedIdentity {
            employee_id: identity.employee_id.clone(),
            session_id: identity.session_id.clone(),
            session_generation: identity.session_generation as f64,
            owner: None,
            container_id: identity.container_id.clone(),
            credential_id: identity.credential_id.clone(),
        }
    }

    #[napi]
    pub fn live(&self, view: OfficeTerminalObservation) -> bool {
        self.worker.live(&Terminal {
            session_id: &view.session_id,
            owner_present: view.owner_present,
            container_id: view.container_id.as_deref(),
            operation_id: view.operation_id.as_deref(),
            dispatch_held: view.dispatch_held,
            continuation_current: view.continuation_current,
            input_held: view.input_held,
            pane_exited: view.pane_exited,
            original_preparing: view.original_preparing,
            has_process: view.has_process,
            stopped: view.stopped,
        })
    }
}
