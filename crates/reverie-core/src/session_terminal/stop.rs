//! Ordered effects for stopping the selected console and mux transports.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StopClient {
    Absent,
    Viewer,
    Console,
}

/// A detach cannot signal either process. A candidate cleanup may stop only
/// its proven original transport and must confirm exit before discarding it.
#[derive(Clone, Copy)]
pub(crate) enum StopTarget {
    Detach,
    Direct,
    Mux,
    CandidateDirect(StopClient),
    CandidatePane(StopClient),
    CandidateEmpty(StopClient),
}

impl StopTarget {
    pub(crate) fn killing(self) -> bool {
        !matches!(self, Self::Detach)
    }

    pub(crate) fn candidate_client(self) -> Option<StopClient> {
        match self {
            Self::CandidateDirect(client)
            | Self::CandidatePane(client)
            | Self::CandidateEmpty(client) => Some(client),
            Self::Direct | Self::Mux | Self::Detach => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct StopRequest {
    pub(crate) client: StopClient,
    pub(crate) target: StopTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopClientEffect {
    None,
    EndViewer,
    StopConsole,
    RequireConsoleExit,
    DetachConsole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopMuxEffect {
    None,
    Detach,
    End,
    EndCandidate,
    VerifyEmpty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopMuxObservation {
    NotIssued { registered: bool },
    Acknowledged { registered: bool },
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopMuxOutcome {
    Confirmed,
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
        let target = request.target;
        let kill_pane = target.killing();
        let client = match request.client {
            StopClient::Absent => StopClientEffect::None,
            StopClient::Viewer => StopClientEffect::EndViewer,
            StopClient::Console if !kill_pane => StopClientEffect::DetachConsole,
            StopClient::Console if target.candidate_client().is_some() => {
                StopClientEffect::RequireConsoleExit
            }
            StopClient::Console => StopClientEffect::StopConsole,
        };
        let mux = match target {
            StopTarget::Detach => StopMuxEffect::Detach,
            StopTarget::Direct | StopTarget::CandidateDirect(_) => StopMuxEffect::None,
            StopTarget::Mux => StopMuxEffect::End,
            StopTarget::CandidatePane(_) => StopMuxEffect::EndCandidate,
            StopTarget::CandidateEmpty(_) => StopMuxEffect::VerifyEmpty,
        };
        Self {
            kill_pane,
            client,
            mux,
        }
    }
}

impl StopMuxEffect {
    pub(super) fn settled(self, observation: StopMuxObservation) -> StopMuxOutcome {
        use StopMuxObservation::{Acknowledged, NotIssued};
        // A missing row is sufficient only when no command was needed. An
        // acknowledgement cannot authorize retiring a slot occupied again.
        match (self, observation) {
            (Self::None | Self::Detach, NotIssued { .. })
            | (Self::End | Self::VerifyEmpty, NotIssued { registered: false })
            | (Self::End | Self::EndCandidate, Acknowledged { registered: false }) => {
                StopMuxOutcome::Confirmed
            }
            (Self::EndCandidate, Acknowledged { registered: true })
            | (Self::VerifyEmpty, NotIssued { registered: true }) => {
                StopMuxOutcome::CandidateRemains
            }
            _ => StopMuxOutcome::Unconfirmed,
        }
    }
}
