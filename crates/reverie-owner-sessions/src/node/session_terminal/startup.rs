use super::OfficeSessionTerminal;
use napi_derive::napi;
use reverie_core::provider_launch::LaunchPlacement;
use reverie_core::session_terminal::startup::{
    DirectPtyVacancy, SessionStartObservation, SessionStartRefusal,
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
pub enum OfficeSessionStartRefusal {
    Changed,
    BoxedMuxRequired,
    LocalMuxRequired,
    Closing,
    OwnerStopHeld,
    RespawnBlocked,
    Running,
}

#[napi(object, object_to_js = false)]
pub struct OfficeSessionStartObservation {
    pub admitted: bool,
    pub mux: bool,
    pub mux_requested: bool,
    pub pane: bool,
    pub client: bool,
    pub owner_stop: bool,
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
}

impl OfficeSessionStartObservation {
    pub(in crate::node) fn with_placement(
        self,
        placement: &LaunchPlacement,
    ) -> SessionStartObservation {
        SessionStartObservation {
            admitted: self.admitted,
            mux: self.mux,
            mux_requested: self.mux_requested,
            pane: self.pane,
            client: self.client,
            owner_stop: self.owner_stop,
            boxed_continuation: placement.boxed_continuation(),
            resource_replacement: placement.resource_replacement(),
        }
    }
}

impl From<SessionStartRefusal> for OfficeSessionStartRefusal {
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
