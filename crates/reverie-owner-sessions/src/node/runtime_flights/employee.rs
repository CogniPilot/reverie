//! Node transport for the employee lifecycle claim registry.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::runtime_flights::employee::{EmployeeRuntimeClaim, EmployeeRuntimeFlights};

pub mod wake;

#[napi]
pub struct OfficeEmployeeRuntimeClaim(EmployeeRuntimeClaim);

#[napi(object, object_from_js = false)]
pub struct OfficeRestartRollback {
    pub desired_running: Option<bool>,
}

#[napi]
impl OfficeEmployeeRuntimeClaim {
    #[napi(getter)]
    pub fn restart(&self) -> bool {
        self.0.is_restart()
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeEmployeeRuntimeFlights(EmployeeRuntimeFlights);

#[napi]
impl OfficeEmployeeRuntimeFlights {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn begin_restart(
        &mut self,
        session: Utf16String,
        desired_running: Option<bool>,
    ) -> Option<OfficeEmployeeRuntimeClaim> {
        self.0
            .begin_restart(session.to_vec(), desired_running)
            .map(OfficeEmployeeRuntimeClaim)
    }

    #[napi]
    pub fn begin_wake(&mut self, session: Utf16String) -> Option<OfficeEmployeeRuntimeClaim> {
        self.0
            .begin_wake(session.to_vec())
            .map(OfficeEmployeeRuntimeClaim)
    }

    #[napi]
    pub fn capture(&self, session: Utf16String) -> Option<OfficeEmployeeRuntimeClaim> {
        self.0.capture(&session).map(OfficeEmployeeRuntimeClaim)
    }

    #[napi]
    pub fn occupied(&self, session: Utf16String) -> bool {
        self.0.occupied(&session)
    }

    #[napi]
    pub fn has_restart(&self, session: Utf16String) -> bool {
        self.0.has_restart(&session)
    }

    #[napi]
    pub fn current(&self, claim: &OfficeEmployeeRuntimeClaim) -> bool {
        self.0.current(&claim.0)
    }

    #[napi]
    pub fn cancel(&mut self, claim: &OfficeEmployeeRuntimeClaim) {
        self.0.cancel(&claim.0);
    }

    #[napi]
    pub fn cancel_session(&mut self, session: Utf16String) {
        self.0.cancel_session(&session);
    }

    #[napi]
    pub fn cancel_for_rebind(
        &mut self,
        session: Utf16String,
        keep: Option<&OfficeEmployeeRuntimeClaim>,
    ) {
        self.0
            .cancel_for_rebind(&session, keep.map(|claim| &claim.0));
    }

    #[napi]
    pub fn finish(&mut self, claim: &OfficeEmployeeRuntimeClaim) -> bool {
        self.0.finish(&claim.0)
    }

    #[napi]
    pub fn restart_current(
        &self,
        claim: &OfficeEmployeeRuntimeClaim,
        running: Option<bool>,
    ) -> bool {
        self.0.restart_current(&claim.0, running)
    }

    #[napi]
    pub fn begin_restart_publication(&mut self, claim: &OfficeEmployeeRuntimeClaim) -> bool {
        self.0.begin_restart_publication(&claim.0)
    }

    #[napi]
    pub fn restart_publication_current(
        &self,
        claim: &OfficeEmployeeRuntimeClaim,
        running: Option<bool>,
    ) -> bool {
        self.0.restart_publication_current(&claim.0, running)
    }

    #[napi]
    pub fn acknowledge_restart_publication(&mut self, claim: &OfficeEmployeeRuntimeClaim) -> bool {
        self.0.acknowledge_restart_publication(&claim.0)
    }

    #[napi]
    pub fn restart_rollback_ready(&self, claim: &OfficeEmployeeRuntimeClaim) -> bool {
        self.0.restart_rollback_ready(&claim.0)
    }

    #[napi]
    pub fn begin_restart_rollback(
        &mut self,
        claim: &OfficeEmployeeRuntimeClaim,
        running: Option<bool>,
    ) -> Option<OfficeRestartRollback> {
        self.0
            .begin_restart_rollback(&claim.0, running)
            .map(|rollback| OfficeRestartRollback {
                desired_running: rollback.desired_running,
            })
    }

    #[napi]
    pub fn restart_rollback_current(
        &self,
        claim: &OfficeEmployeeRuntimeClaim,
        running: Option<bool>,
    ) -> bool {
        self.0.restart_rollback_current(&claim.0, running)
    }
}
