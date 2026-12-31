//! A response belongs to one registered provider, including when a replacement
//! launches with the same visible mode, resume ID, directory and submit time.
use super::{Id, LiveSessions, Revision, SessionCaller, SessionGrant, SessionRead, SessionRequest};
use crate::session_terminal::runtime::{Runtime, RuntimeGeneration};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

/// Lightweight registrations have no terminal. Once a terminal is bound,
/// losing it must never turn the session back into a lightweight projection.
#[derive(Default)]
pub(super) enum ResponseSource {
    #[default]
    Projection,
    Terminal {
        runtime: Weak<RefCell<Runtime>>,
        provider: Weak<RefCell<Revision>>,
    },
}

impl ResponseSource {
    pub(super) fn terminal(
        runtime: &Rc<RefCell<Runtime>>,
        provider: &Rc<RefCell<Revision>>,
    ) -> Self {
        Self::Terminal {
            runtime: Rc::downgrade(runtime),
            provider: Rc::downgrade(provider),
        }
    }

    fn select(&self) -> Option<ResponseScope> {
        match self {
            Self::Projection => Some(ResponseScope::Projection),
            Self::Terminal { runtime, provider } => Some(ResponseScope::Terminal {
                runtime: runtime.upgrade()?.try_borrow().ok()?.generation(),
                provider: provider.upgrade()?.try_borrow().ok()?.clone(),
            }),
        }
    }
}

#[derive(Clone)]
pub(super) enum ResponseScope {
    Projection,
    Terminal {
        runtime: RuntimeGeneration,
        provider: Revision,
    },
}

impl ResponseScope {
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Projection, Self::Projection) => true,
            (
                Self::Terminal { runtime, provider },
                Self::Terminal {
                    runtime: next,
                    provider: after,
                },
            ) => runtime.same(next) && provider.same(after),
            _ => false,
        }
    }
}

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
    pub(super) scope: ResponseScope,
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

    fn response_scope(&self, read: &SessionRead) -> Option<ResponseScope> {
        self.indices
            .get(read.id())?
            .session
            .response_source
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
