//! Ordered effects for stopping the selected console and mux transports.

#[derive(Clone, Copy)]
pub enum StopClient {
    Absent,
    Viewer,
    Console,
}

#[derive(Clone, Copy)]
pub enum StopMux {
    Absent,
    Captured,
    Uncaptured,
    Candidate,
    CandidateEmpty,
}

#[derive(Clone, Copy)]
pub struct StopRequest {
    pub kill_pane: bool,
    pub client: StopClient,
    pub mux: StopMux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopClientEffect {
    None,
    EndViewer,
    StopConsole,
    DetachConsole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopMuxEffect {
    None,
    Detach,
    Clear,
    End,
    EndCandidate,
    VerifyEmpty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopMuxOutcome {
    Confirmed,
    CandidateUnconfirmed,
    CandidateRemains,
    Unconfirmed,
}

#[derive(Clone, Copy)]
pub(super) struct StopPlan {
    pub(super) kill_pane: bool,
    pub(super) client: StopClientEffect,
    pub(super) mux: StopMuxEffect,
}

impl From<StopRequest> for StopPlan {
    fn from(request: StopRequest) -> Self {
        let client = match request.client {
            StopClient::Absent => StopClientEffect::None,
            StopClient::Viewer => StopClientEffect::EndViewer,
            StopClient::Console if request.kill_pane => StopClientEffect::StopConsole,
            StopClient::Console => StopClientEffect::DetachConsole,
        };
        let mux = if request.kill_pane {
            match request.mux {
                StopMux::Absent => StopMuxEffect::None,
                StopMux::Captured => StopMuxEffect::End,
                StopMux::Uncaptured => StopMuxEffect::Clear,
                StopMux::Candidate => StopMuxEffect::EndCandidate,
                StopMux::CandidateEmpty => StopMuxEffect::VerifyEmpty,
            }
        } else {
            StopMuxEffect::Detach
        };
        Self {
            kill_pane: request.kill_pane,
            client,
            mux,
        }
    }
}

impl StopMuxEffect {
    pub(super) fn settled(self, killed: bool, registered: bool) -> StopMuxOutcome {
        match self {
            Self::EndCandidate if !killed => StopMuxOutcome::CandidateUnconfirmed,
            Self::EndCandidate | Self::VerifyEmpty if registered => {
                StopMuxOutcome::CandidateRemains
            }
            Self::End if !killed && registered => StopMuxOutcome::Unconfirmed,
            _ => StopMuxOutcome::Confirmed,
        }
    }
}
