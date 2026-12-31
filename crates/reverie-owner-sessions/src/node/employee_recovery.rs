//! Node adapter for the original employee recovery dispatch gate.

use napi_derive::napi;
use reverie_core::employee_recovery::DispatchGate;

use super::session_terminal::OfficeSessionTerminal;

#[napi]
#[derive(Default)]
pub struct OfficeEmployeeRecoveryDispatch(DispatchGate);

#[napi(string_enum = "kebab-case")]
pub enum OfficeStoppedEmployeeRecovery {
    Capture,
    Current,
    Fence,
    CanRelease,
    Release,
    Released,
}

#[napi]
impl OfficeSessionTerminal {
    #[napi(getter)]
    pub fn input_recovery_held(&self) -> bool {
        self.terminal.input_recovery_held()
    }

    #[napi]
    pub fn retain_employee_recovery(
        &mut self,
        original: &mut OfficeEmployeeRecoveryDispatch,
    ) -> bool {
        self.terminal.retain_employee_recovery(&mut original.0)
    }

    #[napi]
    pub fn owns_employee_recovery(&self, original: &OfficeEmployeeRecoveryDispatch) -> bool {
        self.terminal.employee_recovery().owns(&original.0)
    }

    #[napi]
    pub fn release_refused_employee_recovery(
        &mut self,
        original: &OfficeEmployeeRecoveryDispatch,
    ) -> bool {
        self.terminal.release_refused_employee_recovery(&original.0)
    }

    #[napi]
    pub fn stopped_employee_recovery(
        &mut self,
        original: &mut OfficeEmployeeRecoveryDispatch,
        action: OfficeStoppedEmployeeRecovery,
    ) -> bool {
        let gate = &mut original.0;
        match action {
            OfficeStoppedEmployeeRecovery::Capture => {
                self.terminal.employee_recovery().capture_stopped(gate)
            }
            OfficeStoppedEmployeeRecovery::Current => {
                self.terminal.employee_recovery().stopped_current(gate)
            }
            OfficeStoppedEmployeeRecovery::Fence => {
                self.terminal.employee_recovery().fence_stopped(gate)
            }
            OfficeStoppedEmployeeRecovery::CanRelease => self
                .terminal
                .employee_recovery()
                .stopped_release_admitted(gate),
            OfficeStoppedEmployeeRecovery::Release => {
                if !self.terminal.release_stopped_employee_recovery(gate) {
                    return false;
                }
                self.supersede_provider_reply();
                true
            }
            OfficeStoppedEmployeeRecovery::Released => {
                self.terminal.employee_recovery().stopped_released(gate)
            }
        }
    }
}

#[napi]
impl OfficeEmployeeRecoveryDispatch {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn phase(&self) -> &'static str {
        self.0.phase().as_str()
    }

    #[napi(getter)]
    pub fn issued(&self) -> bool {
        self.0.issued()
    }

    #[napi(getter)]
    pub fn acknowledged(&self) -> bool {
        self.0.acknowledged()
    }

    #[napi(getter)]
    pub fn retained_observation(&self) -> bool {
        self.0.retained_observation()
    }

    #[napi]
    pub fn acknowledge_publication(&mut self) -> bool {
        self.0.acknowledge_publication()
    }

    #[napi]
    pub fn arm_retained_observation(&mut self) -> bool {
        self.0.arm_retained_observation()
    }

    #[napi]
    pub fn allows_continuation(&self, observation: bool) -> bool {
        self.0.allows_continuation(observation)
    }

    #[napi]
    pub fn arm_continuation(
        &mut self,
        parent: &OfficeEmployeeRecoveryDispatch,
        observation: bool,
    ) -> bool {
        self.0.arm_continuation(&parent.0, observation)
    }

    #[napi]
    pub fn claim_dispatch(&mut self, observation: bool) -> bool {
        self.0.claim_dispatch(observation)
    }

    #[napi]
    pub fn mark_observed(&mut self) -> bool {
        self.0.mark_observed()
    }

    #[napi]
    pub fn refuse_unissued(&mut self) -> bool {
        self.0.refuse_unissued()
    }

    #[napi]
    pub fn hold(&mut self) {
        self.0.hold();
    }
}
