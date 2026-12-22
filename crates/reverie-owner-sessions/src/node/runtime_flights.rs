use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::runtime_flights::{RestartEvidence, RuntimeFlights};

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
pub struct OfficeRuntimeFlights(RuntimeFlights);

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
        self.0.claim(id.to_vec(), ())
    }

    #[napi]
    pub fn release(&mut self, id: Utf16String, generation: u32) -> bool {
        self.0.release(&id, generation)
    }
}

/// The console requests the cleanup effects under an exact native claim.
#[napi]
#[derive(Default)]
pub struct OfficeSessionCleanupFlights(RuntimeFlights<bool>);

#[napi]
impl OfficeSessionCleanupFlights {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn size(&self) -> u32 {
        self.0.count().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn has(&self, id: Utf16String) -> bool {
        self.0.current(&id).is_some()
    }

    #[napi]
    pub fn killing(&self, id: Utf16String) -> bool {
        self.0.detail(&id).copied().unwrap_or_default()
    }

    #[napi]
    pub fn claim(&mut self, id: Utf16String, killing: bool) -> Option<u32> {
        self.0.claim(id.to_vec(), killing)
    }

    #[napi]
    pub fn release(&mut self, id: Utf16String, generation: u32) -> bool {
        self.0.release(&id, generation)
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0.clear();
    }
}
