//! Node values for the application-owned mode-switch transaction.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::runtime::ModeSwitchOperation;
use reverie_contracts::session_mode_api;
use reverie_core::session_terminal::runtime::mode_switch::{
    Admission, Begin, Denial, RestartOutcome, Settlement,
};

#[napi]
pub fn office_session_mode(wire: String) -> Option<String> {
    session_mode_api::target(&wire)
}

#[napi(object, object_to_js = false)]
pub struct OfficeModeAdmission {
    pub local: bool,
    pub pinned: bool,
    pub enabled: bool,
    pub occupied: bool,
    pub busy: bool,
}

#[napi]
pub struct OfficeModeSwitch(pub(super) ModeSwitchOperation);

#[napi(string_enum = "lowercase")]
pub enum OfficeRestartOutcome {
    Restarted,
    Refused,
    Unconfirmed,
}

impl From<OfficeRestartOutcome> for RestartOutcome {
    fn from(outcome: OfficeRestartOutcome) -> Self {
        match outcome {
            OfficeRestartOutcome::Restarted => Self::Restarted,
            OfficeRestartOutcome::Refused => Self::Refused,
            OfficeRestartOutcome::Unconfirmed => Self::Unconfirmed,
        }
    }
}

#[napi]
impl OfficeModeSwitch {
    #[napi(getter)]
    pub fn original(&self) -> Utf16String {
        self.0.original().to_vec().into()
    }

    #[napi]
    pub fn admit(&mut self, facts: OfficeModeAdmission) -> Option<&'static str> {
        self.0
            .admit(Admission {
                local: facts.local,
                pinned: facts.pinned,
                enabled: facts.enabled,
                occupied: facts.occupied,
                busy: facts.busy,
            })
            .map(|denial| match denial {
                Denial::Placement => "placement",
                Denial::Unpinned => "unpinned",
                Denial::Unchanged => "unchanged",
                Denial::Disabled => "disabled",
                Denial::Occupied => "occupied",
                Denial::Busy => "busy",
                Denial::Stale => "stale",
            })
    }

    #[napi]
    pub fn begin(&mut self, original: bool, busy: bool) -> &'static str {
        match self.0.begin(original, busy) {
            Begin::Select => "select",
            Begin::Busy => "busy",
            Begin::Stale => "stale",
        }
    }

    #[napi]
    pub fn select(&mut self, original: bool, accepts_prompts: bool) -> bool {
        self.0.select(original, accepts_prompts)
    }

    #[napi]
    pub fn restore(&mut self, original: bool, accepts_prompts: bool) -> bool {
        self.0.restore(original, accepts_prompts)
    }

    #[napi]
    pub fn current(&self) -> bool {
        self.0.current()
    }

    #[napi]
    pub fn settle(&mut self, original: bool, observed: OfficeRestartOutcome) -> &'static str {
        match self.0.settle(original, observed.into()) {
            Settlement::Publish => "publish",
            Settlement::Restore => "restore",
            Settlement::Hold => "hold",
            Settlement::Stale => "stale",
        }
    }
}
