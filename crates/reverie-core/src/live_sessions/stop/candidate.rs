//! Failed launches can leave a local client, an original pane, or neither.
//! A PID alone and an unguarded lookup are never authority to signal a job.
use super::{SessionStop, StopClient, StopSelection, StopTarget};
use crate::session_terminal::SessionTerminal;

pub enum CandidateMux<'a> {
    Direct,
    Empty,
    Guarded {
        session: &'a [u16],
        owner: Option<&'a [u16]>,
    },
    Unverified,
}

pub enum CandidateClient {
    Absent,
    Viewer,
    VerifiedConsole,
    Unverified,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CandidateError {
    Unavailable,
    UnverifiedClient,
    Changed,
}

impl StopSelection {
    pub fn candidate(
        self,
        terminal: &SessionTerminal,
        admitted: bool,
        mux: CandidateMux<'_>,
        client: CandidateClient,
    ) -> Result<SessionStop, CandidateError> {
        if !self.current() || !terminal.capture_current(&self.transport) {
            return Err(CandidateError::Changed);
        }
        if !admitted || !terminal.owns_candidate_transport() || !terminal.stop_available() {
            return Err(CandidateError::Unavailable);
        }
        let client = match client {
            CandidateClient::Absent => StopClient::Absent,
            CandidateClient::Viewer => StopClient::Viewer,
            CandidateClient::VerifiedConsole => StopClient::Console,
            CandidateClient::Unverified => return Err(CandidateError::UnverifiedClient),
        };
        let target = match mux {
            CandidateMux::Guarded { session, owner }
                if session == self.session.id() && self.session.owned_by(owner) =>
            {
                StopTarget::CandidatePane(client)
            }
            CandidateMux::Guarded { .. } | CandidateMux::Unverified => {
                return Err(CandidateError::Unavailable);
            }
            _ if client == StopClient::Absent && terminal.live_status().client_pid().is_some() => {
                return Err(CandidateError::Unavailable);
            }
            CandidateMux::Empty => StopTarget::CandidateEmpty(client),
            CandidateMux::Direct => StopTarget::CandidateDirect(client),
        };
        Ok(self.into_stop(target))
    }
}
