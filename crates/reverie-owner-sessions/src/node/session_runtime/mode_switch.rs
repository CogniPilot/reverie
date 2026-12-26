//! Carry the session's native mode-switch transaction through the paired console.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::session_mode_api;
use reverie_core::session_terminal::runtime::{
    Runtime,
    mode_switch::{Admission, Begin, Denial, ModeSwitch, RestartOutcome, Settlement},
};
use std::{cell::RefCell, rc::Rc};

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
pub struct OfficeModeSwitch {
    runtime: Rc<RefCell<Runtime>>,
    change: ModeSwitch,
}

impl OfficeModeSwitch {
    pub(super) fn plan(runtime: Rc<RefCell<Runtime>>, target: Utf16String) -> Self {
        let change = ModeSwitch::plan(&runtime.borrow(), target.to_vec());
        Self { runtime, change }
    }
}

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
        self.change.original().to_vec().into()
    }

    #[napi]
    pub fn admit(&mut self, facts: OfficeModeAdmission) -> Option<&'static str> {
        self.change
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
        match self.change.begin(&self.runtime.borrow(), original, busy) {
            Begin::Select => "select",
            Begin::Busy => "busy",
            Begin::Stale => "stale",
        }
    }

    #[napi]
    pub fn select(&mut self, original: bool, accepts_prompts: bool) -> bool {
        self.change
            .select(&mut self.runtime.borrow_mut(), original, accepts_prompts)
    }

    #[napi]
    pub fn restore(&mut self, original: bool, accepts_prompts: bool) -> bool {
        self.change
            .restore(&mut self.runtime.borrow_mut(), original, accepts_prompts)
    }

    #[napi]
    pub fn current(&self) -> bool {
        self.change.current(&self.runtime.borrow())
    }

    #[napi]
    pub fn settle(&mut self, original: bool, observed: OfficeRestartOutcome) -> &'static str {
        match self
            .change
            .settle(&self.runtime.borrow(), original, observed.into())
        {
            Settlement::Publish => "publish",
            Settlement::Restore => "restore",
            Settlement::Hold => "hold",
            Settlement::Stale => "stale",
        }
    }
}
