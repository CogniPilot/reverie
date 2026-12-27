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
        let kill_pane = !matches!(target, StopTarget::Detach);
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
    pub(super) fn settled(self, killed: bool, registered: bool) -> StopMuxOutcome {
        match self {
            Self::EndCandidate if !killed => StopMuxOutcome::Unconfirmed,
            Self::EndCandidate | Self::VerifyEmpty if registered => {
                StopMuxOutcome::CandidateRemains
            }
            Self::End if !killed && registered => StopMuxOutcome::Unconfirmed,
            _ => StopMuxOutcome::Confirmed,
        }
    }
}
