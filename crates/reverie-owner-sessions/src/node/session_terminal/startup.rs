use super::OfficeSessionTerminal;
use napi_derive::napi;
use reverie_core::session_terminal::startup::{
    DirectPtyVacancy, SessionLaunchRoute, SessionStartKind, SessionStartObservation,
    SessionStartRefusal,
};

#[napi]
pub struct OfficeDirectPtyVacancy {
    original: DirectPtyVacancy,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeSessionStartKind {
    Interactive,
    Shell,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeSessionStartDecision {
    Mux,
    Direct,
    RetainedPane,
    Changed,
    BoxedMuxRequired,
    LocalMuxRequired,
    Closing,
    OwnerStopHeld,
    RespawnBlocked,
    Running,
}

impl OfficeSessionStartDecision {
    pub(in crate::node) fn route(&self) -> Option<SessionLaunchRoute> {
        match self {
            Self::Mux => Some(SessionLaunchRoute::Mux),
            Self::Direct => Some(SessionLaunchRoute::Direct),
            Self::RetainedPane => Some(SessionLaunchRoute::RetainedPane),
            _ => None,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeSessionStartObservation {
    pub admitted: bool,
    pub mux: bool,
    pub mux_requested: bool,
    pub pane: bool,
    pub client: bool,
    pub owner_stop: bool,
    pub boxed_continuation: bool,
    pub resource_replacement: bool,
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn direct_pty_vacancy(&self) -> Option<OfficeDirectPtyVacancy> {
        self.terminal
            .direct_pty_vacancy()
            .map(|original| OfficeDirectPtyVacancy { original })
    }

    #[napi]
    pub fn direct_pty_vacancy_current(&self, vacancy: &OfficeDirectPtyVacancy) -> bool {
        self.terminal.direct_pty_vacancy_current(&vacancy.original)
    }

    #[napi]
    pub fn session_start_decision(
        &self,
        kind: OfficeSessionStartKind,
        observation: OfficeSessionStartObservation,
    ) -> OfficeSessionStartDecision {
        let kind = match kind {
            OfficeSessionStartKind::Interactive => SessionStartKind::Interactive,
            OfficeSessionStartKind::Shell => SessionStartKind::Shell,
        };
        let observation = SessionStartObservation {
            admitted: observation.admitted,
            mux: observation.mux,
            mux_requested: observation.mux_requested,
            pane: observation.pane,
            client: observation.client,
            owner_stop: observation.owner_stop,
            boxed_continuation: observation.boxed_continuation,
            resource_replacement: observation.resource_replacement,
        };
        match self.terminal.session_start_route(kind, &observation) {
            Ok(SessionLaunchRoute::Mux) => OfficeSessionStartDecision::Mux,
            Ok(SessionLaunchRoute::Direct) => OfficeSessionStartDecision::Direct,
            Ok(SessionLaunchRoute::RetainedPane) => OfficeSessionStartDecision::RetainedPane,
            Err(reason) => reason.into(),
        }
    }
}

impl From<SessionStartRefusal> for OfficeSessionStartDecision {
    fn from(reason: SessionStartRefusal) -> Self {
        match reason {
            SessionStartRefusal::Changed => Self::Changed,
            SessionStartRefusal::BoxedMuxRequired => Self::BoxedMuxRequired,
            SessionStartRefusal::LocalMuxRequired => Self::LocalMuxRequired,
            SessionStartRefusal::Closing => Self::Closing,
            SessionStartRefusal::OwnerStopHeld => Self::OwnerStopHeld,
            SessionStartRefusal::RespawnBlocked => Self::RespawnBlocked,
            SessionStartRefusal::Running => Self::Running,
        }
    }
}
