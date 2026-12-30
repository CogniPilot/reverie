//! A single-use selection made before reading any console or mux adapter.
use super::{OfficeSessionStop, OfficeSessionTerminal};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_core::live_sessions::stop::{
    CandidateClient, CandidateError, CandidateMux, StopSelection,
};

#[napi]
pub struct OfficeCandidateStop(Option<StopSelection>);

#[napi(string_enum = "kebab-case")]
pub enum OfficeCandidateClient {
    Absent,
    Viewer,
    VerifiedConsole,
    Unverified,
}

#[napi(object, object_to_js = false)]
pub struct OfficeCandidatePane {
    pub session_id: Utf16String,
    pub owner: Option<Utf16String>,
    pub same_record: bool,
    pub guarded: bool,
    pub remote: bool,
    pub docker: bool,
    pub discovered: bool,
}

#[napi(object, object_to_js = false)]
pub struct OfficeCandidateObservation {
    pub admitted: bool,
    pub client: OfficeCandidateClient,
    pub multiplexed: bool,
    pub has_slot: bool,
    pub pane: Option<OfficeCandidatePane>,
}

impl OfficeCandidateObservation {
    fn mux(&self) -> CandidateMux<'_> {
        match (self.multiplexed, self.has_slot, &self.pane) {
            (false, false, None) => CandidateMux::Direct,
            (true, false, None) => CandidateMux::Empty,
            (true, true, Some(pane))
                if pane.same_record
                    && pane.guarded
                    && !pane.remote
                    && !pane.docker
                    && !pane.discovered =>
            {
                CandidateMux::Guarded {
                    session: &pane.session_id,
                    owner: pane.owner.as_deref(),
                }
            }
            _ => CandidateMux::Unverified,
        }
    }
}

#[napi]
pub fn office_select_candidate_stop(terminal: &OfficeSessionTerminal) -> OfficeCandidateStop {
    OfficeCandidateStop(Some(StopSelection::capture(
        &terminal.subject,
        &terminal.terminal,
    )))
}

#[napi]
impl OfficeCandidateStop {
    #[napi]
    pub fn admit(
        &mut self,
        terminal: &OfficeSessionTerminal,
        observed: OfficeCandidateObservation,
    ) -> Result<OfficeSessionStop> {
        let selected = self.0.take().ok_or_else(|| {
            Error::from_reason("Candidate cleanup required: selection already consumed")
        })?;
        let client = match observed.client {
            OfficeCandidateClient::Absent => CandidateClient::Absent,
            OfficeCandidateClient::Viewer => CandidateClient::Viewer,
            OfficeCandidateClient::VerifiedConsole => CandidateClient::VerifiedConsole,
            OfficeCandidateClient::Unverified => CandidateClient::Unverified,
        };
        selected
            .candidate(
                &terminal.terminal,
                observed.admitted && !terminal.employee_recovery_held(),
                observed.mux(),
                client,
            )
            .map(OfficeSessionStop::from)
            .map_err(|error| {
                let reason = match error {
                    CandidateError::Unavailable => {
                        "original provider stop authority is unavailable"
                    }
                    CandidateError::Changed => "original session changed",
                    CandidateError::UnverifiedClient => "original PTY identity was not verified",
                };
                Error::from_reason(format!("Candidate cleanup required: {reason}"))
            })
    }
}
