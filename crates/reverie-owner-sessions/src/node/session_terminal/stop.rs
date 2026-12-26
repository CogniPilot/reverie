use super::{OfficePaneStop, OfficeSessionTerminal};
use napi_derive::napi;
use reverie_core::session_terminal::{
    StopClient, StopClientEffect, StopMux, StopMuxEffect, StopMuxOutcome, StopRequest,
};

#[napi(string_enum = "lowercase")]
pub enum OfficeStopClient {
    Absent,
    Viewer,
    Console,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeStopMux {
    Absent,
    Captured,
    Uncaptured,
    Candidate,
    CandidateEmpty,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeStopClientEffect {
    None,
    EndViewer,
    StopConsole,
    DetachConsole,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeStopMuxEffect {
    None,
    Detach,
    Clear,
    End,
    EndCandidate,
    VerifyEmpty,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeStopMuxOutcome {
    Confirmed,
    CandidateUnconfirmed,
    CandidateRemains,
    Unconfirmed,
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn begin_stop(
        &mut self,
        kill_pane: bool,
        client: OfficeStopClient,
        mux: OfficeStopMux,
    ) -> Option<OfficePaneStop> {
        let request = StopRequest {
            kill_pane,
            client: match client {
                OfficeStopClient::Absent => StopClient::Absent,
                OfficeStopClient::Viewer => StopClient::Viewer,
                OfficeStopClient::Console => StopClient::Console,
            },
            mux: match mux {
                OfficeStopMux::Absent => StopMux::Absent,
                OfficeStopMux::Captured => StopMux::Captured,
                OfficeStopMux::Uncaptured => StopMux::Uncaptured,
                OfficeStopMux::Candidate => StopMux::Candidate,
                OfficeStopMux::CandidateEmpty => StopMux::CandidateEmpty,
            },
        };
        let claim = self.terminal.begin_stop(request)?;
        self.launch_timer = None;
        self.compaction_timer = None;
        Some(OfficePaneStop(claim))
    }

    #[napi]
    pub fn take_stop_client(&mut self, claim: &OfficePaneStop) -> Option<OfficeStopClientEffect> {
        Some(match self.terminal.take_stop_client(&claim.0)? {
            StopClientEffect::None => OfficeStopClientEffect::None,
            StopClientEffect::EndViewer => OfficeStopClientEffect::EndViewer,
            StopClientEffect::StopConsole => OfficeStopClientEffect::StopConsole,
            StopClientEffect::DetachConsole => OfficeStopClientEffect::DetachConsole,
        })
    }

    #[napi]
    pub fn settle_stop_client(&mut self, claim: &OfficePaneStop) -> Option<OfficeStopMuxEffect> {
        Some(match self.terminal.settle_stop_client(&claim.0)? {
            StopMuxEffect::None => OfficeStopMuxEffect::None,
            StopMuxEffect::Detach => OfficeStopMuxEffect::Detach,
            StopMuxEffect::Clear => OfficeStopMuxEffect::Clear,
            StopMuxEffect::End => OfficeStopMuxEffect::End,
            StopMuxEffect::EndCandidate => OfficeStopMuxEffect::EndCandidate,
            StopMuxEffect::VerifyEmpty => OfficeStopMuxEffect::VerifyEmpty,
        })
    }

    #[napi]
    pub fn settle_stop_mux(
        &mut self,
        claim: &OfficePaneStop,
        killed: bool,
        registered: bool,
    ) -> Option<OfficeStopMuxOutcome> {
        Some(
            match self
                .terminal
                .settle_stop_mux(&claim.0, killed, registered)?
            {
                StopMuxOutcome::Confirmed => OfficeStopMuxOutcome::Confirmed,
                StopMuxOutcome::CandidateUnconfirmed => OfficeStopMuxOutcome::CandidateUnconfirmed,
                StopMuxOutcome::CandidateRemains => OfficeStopMuxOutcome::CandidateRemains,
                StopMuxOutcome::Unconfirmed => OfficeStopMuxOutcome::Unconfirmed,
            },
        )
    }
}
