//! Project the native session stop to the console's transport callbacks.
use super::OfficeSessionTerminal;
use crate::node::provider_hooks::OfficeHookAuthority;
use napi::{Error, Result};
use napi_derive::napi;
use reverie_core::{
    live_sessions::stop::{SessionStop, StopError},
    session_terminal::{StopClient, StopClientEffect, StopMuxEffect, StopMuxObservation},
};

#[napi(string_enum = "lowercase")]
pub enum OfficeStopClient {
    Absent,
    Viewer,
    Console,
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

#[napi(string_enum = "kebab-case")]
pub enum OfficeMuxEndReply {
    NotIssued,
    Acknowledged,
    Refused,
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
    pub fn new(terminal: &OfficeSessionTerminal, killing: bool, multiplexed: bool) -> Self {
        Self(SessionStop::capture(
            &terminal.subject,
            &terminal.terminal,
            killing,
            multiplexed,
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
    pub fn begin_with_provider(
        &mut self,
        terminal: &mut OfficeSessionTerminal,
        hooks: &mut OfficeHookAuthority,
        client: OfficeStopClient,
    ) -> Result<()> {
        let client = match client {
            OfficeStopClient::Absent => StopClient::Absent,
            OfficeStopClient::Viewer => StopClient::Viewer,
            OfficeStopClient::Console => StopClient::Console,
        };
        self.0
            .begin(&mut terminal.terminal, &mut hooks.authority, client)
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
    pub fn settle_registration(
        &self,
        terminal: &mut OfficeSessionTerminal,
        reply: OfficeMuxEndReply,
        registered: bool,
    ) -> Result<()> {
        let observation = match reply {
            OfficeMuxEndReply::NotIssued => StopMuxObservation::NotIssued { registered },
            OfficeMuxEndReply::Acknowledged => StopMuxObservation::Acknowledged { registered },
            OfficeMuxEndReply::Refused => StopMuxObservation::Refused,
        };
        self.0
            .settle_mux(&mut terminal.terminal, observation)
            .map_err(|error| self.error(error))
    }

    #[napi]
    pub fn finish(&mut self, terminal: &mut OfficeSessionTerminal) -> bool {
        self.0.finish(&mut terminal.terminal)
    }
}
