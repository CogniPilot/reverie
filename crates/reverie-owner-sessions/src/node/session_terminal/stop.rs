//! Project the native session stop to the console's transport callbacks.
use super::super::{session_identity::OfficeSessionSource, session_runtime::OfficeSessionRuntime};
use super::OfficeSessionTerminal;
use napi::{Error, Result};
use napi_derive::napi;
use reverie_core::{
    live_sessions::stop::{SessionStop, StopError},
    session_terminal::{StopClient, StopClientEffect, StopMuxEffect, StopTarget},
};

#[napi(string_enum = "lowercase")]
pub enum OfficeStopClient {
    Absent,
    Viewer,
    Console,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeStopTarget {
    Detach,
    Direct,
    Mux,
    CandidateDirect,
    CandidatePane,
    CandidateEmpty,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeStopClientEffect {
    None,
    EndViewer,
    StopConsole,
    RequireConsoleExit,
    DetachConsole,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeStopMuxEffect {
    None,
    Detach,
    End,
    EndCandidate,
    VerifyEmpty,
}

#[napi]
pub struct OfficeSessionStop(pub(in crate::node) SessionStop);

impl OfficeSessionStop {
    fn error(&self, error: StopError) -> Error {
        let reason = match error {
            StopError::SessionChanged => "original session changed",
            StopError::InProgress => "a stop is already in progress",
            StopError::OutOfOrder => "original stop changed",
            StopError::Unconfirmed => "original mux stop was not confirmed",
            StopError::CandidateRemains => "a mux record remains after the original stop",
        };
        Error::from_reason(format!("{}: {reason}", self.failure()))
    }
}

#[napi]
impl OfficeSessionStop {
    #[napi(constructor)]
    pub fn new(
        source: &OfficeSessionSource,
        runtime: &OfficeSessionRuntime,
        terminal: &OfficeSessionTerminal,
        target: OfficeStopTarget,
    ) -> Self {
        let target = match target {
            OfficeStopTarget::Detach => StopTarget::Detach,
            OfficeStopTarget::Direct => StopTarget::Direct,
            OfficeStopTarget::Mux => StopTarget::Mux,
            OfficeStopTarget::CandidateDirect => StopTarget::CandidateDirect,
            OfficeStopTarget::CandidatePane => StopTarget::CandidatePane,
            OfficeStopTarget::CandidateEmpty => StopTarget::CandidateEmpty,
        };
        Self(SessionStop::capture(
            &source.shared(),
            runtime.shared(),
            &terminal.terminal,
            target,
        ))
    }

    #[napi(getter)]
    pub fn failure(&self) -> String {
        if self.0.is_candidate() {
            "Candidate cleanup required".into()
        } else {
            "Session stop required".into()
        }
    }

    #[napi]
    pub fn current(&self, terminal: &OfficeSessionTerminal) -> bool {
        self.0.current(&terminal.terminal)
    }

    #[napi]
    pub fn begin(
        &mut self,
        terminal: &mut OfficeSessionTerminal,
        client: OfficeStopClient,
    ) -> Result<()> {
        let client = match client {
            OfficeStopClient::Absent => StopClient::Absent,
            OfficeStopClient::Viewer => StopClient::Viewer,
            OfficeStopClient::Console => StopClient::Console,
        };
        self.0
            .begin(&mut terminal.terminal, client)
            .map_err(|error| self.error(error))?;
        terminal.launch_timer = None;
        terminal.compaction_timer = None;
        Ok(())
    }

    #[napi]
    pub fn take_client(
        &self,
        terminal: &mut OfficeSessionTerminal,
    ) -> Result<OfficeStopClientEffect> {
        let effect = self
            .0
            .take_client(&mut terminal.terminal)
            .map_err(|error| self.error(error))?;
        Ok(match effect {
            StopClientEffect::None => OfficeStopClientEffect::None,
            StopClientEffect::EndViewer => OfficeStopClientEffect::EndViewer,
            StopClientEffect::StopConsole => OfficeStopClientEffect::StopConsole,
            StopClientEffect::RequireConsoleExit => OfficeStopClientEffect::RequireConsoleExit,
            StopClientEffect::DetachConsole => OfficeStopClientEffect::DetachConsole,
        })
    }

    #[napi]
    pub fn settle_client(
        &self,
        terminal: &mut OfficeSessionTerminal,
    ) -> Result<OfficeStopMuxEffect> {
        let effect = self
            .0
            .settle_client(&mut terminal.terminal)
            .map_err(|error| self.error(error))?;
        Ok(match effect {
            StopMuxEffect::None => OfficeStopMuxEffect::None,
            StopMuxEffect::Detach => OfficeStopMuxEffect::Detach,
            StopMuxEffect::End => OfficeStopMuxEffect::End,
            StopMuxEffect::EndCandidate => OfficeStopMuxEffect::EndCandidate,
            StopMuxEffect::VerifyEmpty => OfficeStopMuxEffect::VerifyEmpty,
        })
    }

    #[napi]
    pub fn settle_mux(
        &self,
        terminal: &mut OfficeSessionTerminal,
        killed: bool,
        registered: bool,
    ) -> Result<()> {
        self.0
            .settle_mux(&mut terminal.terminal, killed, registered)
            .map_err(|error| self.error(error))
    }

    #[napi]
    pub fn finish(&mut self, terminal: &mut OfficeSessionTerminal) -> bool {
        self.0.finish(&mut terminal.terminal)
    }
}
