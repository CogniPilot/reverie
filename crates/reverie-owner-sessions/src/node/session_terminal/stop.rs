//! Project the native session stop to the console's transport callbacks.
use super::OfficeSessionTerminal;
use crate::node::console_pty::{DirectExit, OfficeConsolePty};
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
    Direct,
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
pub struct OfficeSessionStop {
    plan: SessionStop,
    direct: Option<DirectExit>,
}

impl From<SessionStop> for OfficeSessionStop {
    fn from(plan: SessionStop) -> Self {
        Self { plan, direct: None }
    }
}

impl OfficeSessionStop {
    fn direct_error(&self) -> Error {
        Error::from_reason(format!(
            "{}: original PTY exit was not confirmed",
            self.failure()
        ))
    }

    fn select_exit(
        &self,
        terminal: &OfficeSessionTerminal,
        client: &OfficeStopClient,
        original: Option<&OfficeConsolePty>,
    ) -> Result<Option<DirectExit>> {
        if !self.plan.killing() {
            return Ok(None);
        }
        match (client, &terminal.direct_exit, original) {
            (OfficeStopClient::Direct, Some(exit), Some(child)) if exit.matches(&child.child) => {
                Ok(Some(exit.clone()))
            }
            (OfficeStopClient::Direct, _, _) | (_, Some(_), _) | (_, _, Some(_)) => {
                Err(self.direct_error())
            }
            _ => Ok(None),
        }
    }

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
        Self::from(SessionStop::capture(
            &terminal.subject,
            &terminal.terminal,
            killing,
            multiplexed,
        ))
    }

    #[napi(getter)]
    pub fn failure(&self) -> String {
        if self.plan.is_candidate() {
            "Candidate cleanup required".into()
        } else {
            "Session stop required".into()
        }
    }

    #[napi]
    pub fn current(&self, terminal: &OfficeSessionTerminal) -> bool {
        self.plan.current(&terminal.terminal)
    }

    #[napi]
    pub fn begin_with_provider(
        &mut self,
        terminal: &mut OfficeSessionTerminal,
        hooks: &mut OfficeHookAuthority,
        client: OfficeStopClient,
        original: Option<&OfficeConsolePty>,
    ) -> Result<()> {
        let direct = self.select_exit(terminal, &client, original)?;
        let client = match client {
            OfficeStopClient::Absent => StopClient::Absent,
            OfficeStopClient::Viewer => StopClient::Viewer,
            OfficeStopClient::Console | OfficeStopClient::Direct => StopClient::Console,
        };
        self.plan
            .begin(&mut terminal.terminal, &mut hooks.authority, client)
            .map_err(|error| self.error(error))?;
        self.direct = direct;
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
            .plan
            .take_client(&mut terminal.terminal)
            .map_err(|error| self.error(error))?;
        Ok(match effect {
            StopClientEffect::None => OfficeStopClientEffect::None,
            StopClientEffect::EndViewer => OfficeStopClientEffect::EndViewer,
            StopClientEffect::StopConsole if self.direct.is_none() => {
                OfficeStopClientEffect::StopConsole
            }
            StopClientEffect::StopConsole | StopClientEffect::RequireConsoleExit => {
                OfficeStopClientEffect::RequireConsoleExit
            }
            StopClientEffect::DetachConsole => OfficeStopClientEffect::DetachConsole,
        })
    }

    #[napi]
    pub fn settle_client(
        &self,
        terminal: &mut OfficeSessionTerminal,
    ) -> Result<OfficeStopMuxEffect> {
        if self.direct.as_ref().is_some_and(|exit| !exit.confirmed()) {
            return Err(self.direct_error());
        }
        let effect = self
            .plan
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
        self.plan
            .settle_mux(&mut terminal.terminal, observation)
            .map_err(|error| self.error(error))
    }

    #[napi]
    pub fn finish(&mut self, terminal: &mut OfficeSessionTerminal) -> bool {
        self.plan.finish(&mut terminal.terminal)
    }
}
