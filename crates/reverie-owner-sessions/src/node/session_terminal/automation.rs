//! Keep maintenance and quota-resume state with the terminal that owns their writes.
use super::OfficeSessionTerminal;
use crate::node::{
    limit_resume::{OfficeResumeCapture, OfficeResumeSchedule},
    token_maintenance::{Completed, Dispatch, OfficeMaintenanceMode, OfficeMaintenanceSettings},
};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn maintenance_settings(&self, mode: OfficeMaintenanceMode) -> OfficeMaintenanceSettings {
        self.maintenance.snapshot(mode)
    }

    #[napi(getter)]
    pub fn maintenance_prompt(&self) -> Utf16String {
        self.maintenance.prompt()
    }

    #[napi]
    pub fn configure_maintenance(
        &mut self,
        mode: OfficeMaintenanceMode,
        enabled: bool,
        threshold: Option<f64>,
        prompt: Option<Utf16String>,
    ) -> bool {
        self.maintenance.configure(mode, enabled, threshold, prompt)
    }

    #[napi]
    pub fn start_maintenance(
        &mut self,
        tokens: f64,
        dispatch: Dispatch,
        completed: Completed,
    ) -> Option<OfficeMaintenanceMode> {
        if self.terminal.stopped() || self.terminal.closing() {
            return None;
        }
        self.maintenance.start(tokens, dispatch, completed)
    }

    #[napi]
    pub fn maintenance_cooling(&self, generation: u32) -> bool {
        self.maintenance.cooling(generation)
    }

    #[napi(getter)]
    pub fn resume_enabled(&self) -> bool {
        self.resume.enabled()
    }

    #[napi(getter)]
    pub fn resume_at(&self) -> Option<f64> {
        self.resume.scheduled_at()
    }

    #[napi]
    pub fn configure_resume(&mut self, enabled: bool) -> bool {
        self.resume.configure(enabled)
    }

    #[napi]
    pub fn observe_resume(
        &mut self,
        screen: Utf16String,
        source: OfficeResumeCapture,
        now: f64,
    ) -> Option<OfficeResumeSchedule> {
        if self.terminal.stopped() || self.terminal.closing() {
            return None;
        }
        self.resume.observe_capture(screen, source, now)
    }

    #[napi]
    pub fn restore_resume(
        &mut self,
        enabled: bool,
        resume_at: Option<f64>,
        now: f64,
    ) -> Option<OfficeResumeSchedule> {
        if self.terminal.stopped() || self.terminal.closing() {
            return None;
        }
        self.resume.restore(enabled, resume_at, now)
    }

    #[napi]
    pub fn cancel_resume(&mut self, working: bool) -> bool {
        self.resume.cancel(working)
    }

    #[napi]
    pub fn stop_automation(&mut self) {
        self.maintenance.cancel();
        self.resume.cancel(false);
    }
}
