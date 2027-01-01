//! A response belongs to one registered provider, including when a replacement
//! launches with the same visible mode, resume ID, directory and submit time.
use super::{
    Id, LiveSessions, SessionCaller, SessionGrant, SessionRead, SessionRequest,
    terminal_scope::TerminalScope,
};

#[derive(PartialEq)]
pub struct ResponseObservation {
    pub mode: Id,
    pub working_dir: Option<Id>,
    pub submitted: Option<f64>,
    pub resume_id: Option<Id>,
}

enum State {
    Selected,
    Reading(ResponseObservation),
    Revoked,
}

pub struct SessionResponse {
    request: SessionRequest,
    pub(super) scope: TerminalScope,
    state: State,
}

impl LiveSessions {
    /// Capture the provider before asking the console to observe the row.
    pub fn select_response(&self, id: Id, caller: SessionCaller) -> Option<SessionResponse> {
        let request = self.select_request(id, caller)?;
        let scope = self.response_scope(request.read()?)?;
        Some(SessionResponse {
            request,
            scope,
            state: State::Selected,
        })
    }

    fn response_scope(&self, read: &SessionRead) -> Option<TerminalScope> {
        self.indices
            .get(read.id())?
            .session
            .terminal_source
            .try_borrow()
            .ok()?
            .select()
    }
}

impl SessionResponse {
    pub fn slot(&self) -> u32 {
        self.request.slot()
    }

    fn current(&self, live: &LiveSessions) -> Option<&SessionRead> {
        let read = self.request.read()?;
        (read.current(live) && self.scope.same(&live.response_scope(read)?)).then_some(read)
    }

    /// Once a change has been observed, restoring the old fields cannot
    /// reauthorize an asynchronous read or its cache update.
    pub fn review(
        &mut self,
        live: &LiveSessions,
        caller: &SessionCaller,
        id: &[u16],
        owner: Option<&[u16]>,
        observation: ResponseObservation,
    ) -> bool {
        let unchanged = match &self.state {
            State::Selected => true,
            State::Reading(original) => *original == observation,
            State::Revoked => false,
        };
        if !unchanged
            || self.request.review(live, caller, id, owner) == SessionGrant::Revoked
            || self.current(live).is_none()
        {
            self.state = State::Revoked;
            return false;
        }
        self.state = State::Reading(observation);
        true
    }

    pub fn original(&self, live: &LiveSessions) -> Option<(&SessionRead, &ResponseObservation)> {
        let State::Reading(observation) = &self.state else {
            return None;
        };
        Some((self.current(live)?, observation))
    }
}
