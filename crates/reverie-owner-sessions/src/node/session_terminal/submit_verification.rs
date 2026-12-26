use super::OfficeSessionTerminal;
use napi_derive::napi;
use reverie_core::session_terminal::SubmitVerification;

#[napi]
pub struct OfficeSubmitVerification(SubmitVerification);

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn reserve_submit_verification(&mut self) -> Option<OfficeSubmitVerification> {
        self.terminal
            .reserve_submit_verification()
            .map(OfficeSubmitVerification)
    }

    #[napi]
    pub fn submit_verification_current(&self, verification: &OfficeSubmitVerification) -> bool {
        self.terminal.submit_verification_current(&verification.0)
    }

    #[napi]
    pub fn arm_submit_verification(&mut self, verification: &OfficeSubmitVerification) -> bool {
        self.terminal.arm_submit_verification(&verification.0)
    }

    #[napi(getter)]
    pub fn submit_verification_armed(&self) -> bool {
        self.terminal.submit_verification_armed()
    }

    #[napi]
    pub fn finish_submit_verification(&mut self, verification: &OfficeSubmitVerification) -> bool {
        self.terminal.finish_submit_verification(&verification.0)
    }

    #[napi]
    pub fn discard_submit_verification(&mut self) {
        self.terminal.discard_submit_verification();
    }
}
