//! Checked transport for one wake pass target.
use crate::node::session_terminal::OfficePaneEndResult;
use napi_derive::napi;
use reverie_core::runtime_flights::employee::wake::dispatch::{Dispatch, Observation, Reply, Step};

#[napi(string_enum = "kebab-case")]
pub enum OfficeWakeObservation {
    LocalRunning,
    LocalStopped,
    Healthy,
    Dead,
    Unknown,
    Docker,
}

impl From<OfficeWakeObservation> for Observation {
    fn from(value: OfficeWakeObservation) -> Self {
        match value {
            OfficeWakeObservation::LocalRunning => Self::LocalRunning,
            OfficeWakeObservation::LocalStopped => Self::LocalStopped,
            OfficeWakeObservation::Healthy => Self::Healthy,
            OfficeWakeObservation::Dead => Self::Dead,
            OfficeWakeObservation::Unknown => Self::Unknown,
            OfficeWakeObservation::Docker => Self::Docker,
        }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeWakeReply {
    Restored,
    Refused,
    Attached,
    Stopped,
    Unconfirmed,
}

impl From<OfficeWakeReply> for Reply {
    fn from(value: OfficeWakeReply) -> Self {
        match value {
            OfficeWakeReply::Restored => Self::Restored,
            OfficeWakeReply::Refused => Self::Refused,
            OfficeWakeReply::Attached => Self::Attached,
            OfficeWakeReply::Stopped => Self::Stopped,
            OfficeWakeReply::Unconfirmed => Self::Unconfirmed,
        }
    }
}

fn wire(step: Step) -> &'static str {
    match step {
        Step::Claim => "claim",
        Step::RecordRunning => "record-running",
        Step::HealthUnknown => "native-health-unconfirmed",
        Step::Changed => "changed-or-stopping",
        Step::Limited => "disabled-or-retry-limited",
        Step::Restore => "restore",
        Step::Attach => "attach",
        Step::Inspect => "inspect",
        Step::Announce => "announce",
        Step::Prompt => "prompt",
        Step::Failed => "wake-failed",
        Step::Unconfirmed => "start-unconfirmed",
        Step::Stopped => "docker-destination-stopped",
        Step::Ended => "terminal-ended",
    }
}

#[napi]
pub struct OfficeWakeDispatch(Dispatch);

#[napi]
impl OfficeWakeDispatch {
    #[napi(constructor)]
    pub fn new(automatic: bool) -> Self {
        Self(Dispatch::new(automatic))
    }

    #[napi]
    pub fn prepare(&mut self, observed: OfficeWakeObservation) -> &'static str {
        wire(self.0.prepare(observed.into()))
    }

    #[napi]
    pub fn claimed(
        &mut self,
        current: bool,
        observed: Option<OfficeWakeObservation>,
    ) -> &'static str {
        wire(self.0.claimed(current, observed.map(Into::into)))
    }

    #[napi]
    pub fn started(&mut self, current: bool, reply: OfficeWakeReply) -> &'static str {
        wire(self.0.started(current, reply.into()))
    }

    #[napi]
    pub fn inspected(&mut self, current: bool, result: OfficePaneEndResult) -> &'static str {
        wire(self.0.inspected(current, result.into()))
    }

    #[napi]
    pub fn interrupt(&mut self) -> &'static str {
        wire(self.0.interrupt())
    }
}
