use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::session_runtime_api::decode_interactive_start;
use reverie_core::runtime_flights::{
    RestartEvidence,
    attached_start::{SessionRuntimeFlights, StartEvidence, StartStatus},
};

pub mod attached_start;
pub mod change;
pub mod creation;
pub mod employee;
pub mod launch;
pub mod owner_restart;

#[napi(object, object_to_js = false)]
pub struct OfficeRestartEvidence {
    pub busy: bool,
    pub working: bool,
    pub running_tasks: bool,
    pub open_dialog: bool,
    pub last_submit_at: f64,
    pub last_activity_at: f64,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRestartEligibility {
    pub blocked: bool,
    pub recoverable: bool,
}

#[napi]
pub fn office_restart_eligibility(
    evidence: OfficeRestartEvidence,
    now: f64,
) -> OfficeRestartEligibility {
    let decision = RestartEvidence {
        busy: evidence.busy,
        working: evidence.working,
        running_tasks: evidence.running_tasks,
        open_dialog: evidence.open_dialog,
        last_submit_at: evidence.last_submit_at,
        last_activity_at: evidence.last_activity_at,
    }
    .eligibility(now);
    OfficeRestartEligibility {
        blocked: decision.blocked,
        recoverable: decision.recoverable,
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeRuntimeFlights(SessionRuntimeFlights);

#[napi]
pub fn office_decode_interactive_start(body: String) -> Option<bool> {
    decode_interactive_start(&body)
}

#[napi(object, object_to_js = false)]
pub struct OfficeStartEvidence {
    pub registered: bool,
    pub stopped: bool,
    pub authorized: bool,
    pub busy: bool,
}

impl From<OfficeStartEvidence> for StartEvidence {
    fn from(value: OfficeStartEvidence) -> Self {
        Self {
            registered: value.registered,
            stopped: value.stopped,
            authorized: value.authorized,
            busy: value.busy,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeStartClaim {
    pub generation: Option<u32>,
    pub status: String,
}

fn start_status(status: StartStatus) -> String {
    match status {
        StartStatus::Ready => "ready",
        StartStatus::Changed => "changed",
        StartStatus::Stopped => "stopped",
        StartStatus::Forbidden => "forbidden",
        StartStatus::Busy => "busy",
    }
    .to_owned()
}

#[napi]
impl OfficeRuntimeFlights {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn current(&self, id: Utf16String) -> Option<u32> {
        self.0.current(&id)
    }

    #[napi]
    pub fn claim(&mut self, id: Utf16String) -> Option<u32> {
        self.0.claim_change(id.to_vec())
    }

    #[napi]
    pub fn claim_start(
        &mut self,
        id: Utf16String,
        evidence: OfficeStartEvidence,
    ) -> OfficeStartClaim {
        match self.0.claim_start(id.to_vec(), &evidence.into()) {
            Ok(generation) => OfficeStartClaim {
                generation: Some(generation),
                status: start_status(StartStatus::Ready),
            },
            Err(status) => OfficeStartClaim {
                generation: None,
                status: start_status(status),
            },
        }
    }

    #[napi]
    pub fn observe_start(
        &mut self,
        id: Utf16String,
        generation: u32,
        evidence: OfficeStartEvidence,
    ) -> String {
        start_status(
            self.0
                .observe_start(id.as_ref(), generation, &evidence.into()),
        )
    }

    #[napi]
    pub fn release(&mut self, id: Utf16String, generation: u32) -> bool {
        self.0.release(&id, generation)
    }
}
