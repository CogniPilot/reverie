use napi_derive::napi;
use reverie_application::office_sessions::terminal_timing::LaunchSettlement;
use reverie_core::session_terminal::LaunchSettleOutcome;

#[napi]
pub struct OfficeLaunchSettle(pub(super) LaunchSettlement);

#[napi]
impl OfficeLaunchSettle {
    #[napi]
    pub async fn wait(&self) -> bool {
        self.0.wait().await
    }
}

#[napi(object)]
pub struct OfficeLaunchOutcome {
    pub announce_idle: bool,
    pub refresh: bool,
}

impl From<LaunchSettleOutcome> for OfficeLaunchOutcome {
    fn from(outcome: LaunchSettleOutcome) -> Self {
        Self {
            announce_idle: outcome.announce_idle,
            refresh: outcome.refresh,
        }
    }
}
