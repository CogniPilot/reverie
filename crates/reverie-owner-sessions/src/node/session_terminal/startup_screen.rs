//! First-run pane observations and key receipts owned by the live session.
use super::OfficeSessionTerminal;
use crate::node::{
    deadline::OfficePaneDeadline,
    first_run_scan::{OfficeDecisionAge, OfficeScanStep, OfficeScreenOptions, OfficeStartupStatus},
};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn arm_first_run_scan(&mut self, now: f64) {
        self.first_run.arm(now);
    }

    #[napi]
    pub fn first_run_viewer_attached(&mut self) {
        self.first_run.attached();
    }

    #[napi]
    pub fn carry_first_run_launch(&mut self) -> bool {
        self.first_run.carried()
    }

    #[napi(getter)]
    pub fn first_run_short_of_composer(&self) -> bool {
        self.first_run.short_of_composer()
    }

    #[napi(getter)]
    pub fn first_run_capture_units(&self) -> u32 {
        self.first_run.capture_units()
    }

    #[napi]
    pub fn disarm_first_run_scan(&mut self) {
        self.first_run.disarm();
    }

    #[napi]
    pub fn next_first_run_retry(&mut self) -> Option<OfficePaneDeadline> {
        self.first_run.next_retry()
    }

    #[napi]
    pub fn claim_first_run_read(&mut self, now: f64, retry: Option<u32>) -> Option<u32> {
        if self.terminal.stopped() {
            return None;
        }
        self.first_run
            .claim_read(now, self.terminal.input_held(), retry)
    }

    #[napi]
    pub fn discard_first_run_read(&mut self, claim: u32) {
        self.first_run.discard_read(claim);
    }

    #[napi]
    pub fn observe_first_run_read(
        &mut self,
        claim: u32,
        now: f64,
        screen: Utf16String,
        options: OfficeScreenOptions,
    ) -> OfficeScanStep {
        self.first_run.read_claimed(claim, now, screen, options)
    }

    #[napi]
    pub fn claim_first_run_key(&mut self, claim: u32) -> bool {
        self.first_run.claim_key(claim)
    }

    #[napi]
    pub fn first_run_key_current(&self, claim: u32) -> bool {
        !self.terminal.stopped()
            && !self.terminal.closing()
            && !self.terminal.input_effect_held()
            && self.first_run.key_current(claim)
    }

    #[napi]
    pub fn settle_first_run_key(&mut self, claim: u32, confirmed_refused: bool) {
        self.first_run.settle_key(claim, confirmed_refused);
    }

    #[napi]
    pub fn first_run_status(
        &mut self,
        now: f64,
        screen: Utf16String,
        options: OfficeScreenOptions,
    ) -> Option<OfficeStartupStatus> {
        self.first_run.startup(now, screen, options)
    }

    #[napi]
    pub fn claim_first_run_shape(&mut self, id: String) -> bool {
        self.first_run.claim_shape(id)
    }

    #[napi]
    pub fn observe_first_run_decision(
        &mut self,
        now: f64,
        scope: Option<String>,
        screen: Option<Utf16String>,
        options: OfficeScreenOptions,
        boxed_report: Option<String>,
    ) -> Option<OfficeDecisionAge> {
        self.first_run
            .observe_decision(now, scope, screen, options, boxed_report)
    }
}
