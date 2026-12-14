//! Node transport for boxed provider correlation and terminal eligibility.
use napi_derive::napi;
use reverie_contracts::docker_worker_selection::{self, Publication, SelectedWorker, Terminal};

#[napi]
pub fn office_docker_digest(wire: String) -> napi::Result<String> {
    docker_worker_selection::digest(&wire)
        .map_err(|_| napi::Error::from_reason("Invalid Docker continuation data"))
}

#[napi]
pub fn office_boxed_publication(employee: String, row: String) -> Option<OfficeBoxedPublication> {
    Publication::correlate(&employee, &row)
        .map(|publication| OfficeBoxedPublication { publication })
}

#[napi]
pub struct OfficeBoxedPublication {
    publication: Publication,
}

#[napi]
impl OfficeBoxedPublication {
    #[napi]
    pub fn provider_ready(&self) -> bool {
        self.publication.provider_ready()
    }

    #[napi]
    pub fn selected_worker(&self) -> Option<OfficeSelectedWorker> {
        self.publication
            .selected_worker()
            .map(|worker| OfficeSelectedWorker { worker })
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
