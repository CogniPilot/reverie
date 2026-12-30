//! A process identifies its parent session, not an individual transcript.
//! Keep a stop exclusive and tied to the original roster through exit confirmation.
use super::{AgentRow, SubagentSources, Text};
use std::sync::Arc;

#[derive(Debug, PartialEq, Eq)]
pub enum StopRefusal {
    InvalidSession,
    Busy,
    ForeignProject,
}

/// A session can acquire a child between the asynchronous stop and retirement.
/// A cleared or different watcher cannot attest that the original roster is empty.
pub(crate) struct SessionRoster {
    watcher: Arc<()>,
    session: Text,
}

impl SessionRoster {
    pub(crate) fn empty_in(&self, sources: &SubagentSources) -> bool {
        Arc::ptr_eq(&self.watcher, &sources.identity)
            && !sources.stopping(&self.session)
            && sources.active_in(&self.session).next().is_none()
    }
}

pub struct AgentStop {
    session: Text,
    members: Vec<(Text, u32)>,
    lease: Arc<()>,
    admitted: Option<Vec<u32>>,
}

impl SubagentSources {
    pub(crate) fn roster(&self, session: &[u16]) -> SessionRoster {
        SessionRoster {
            watcher: Arc::clone(&self.identity),
            session: session.to_vec(),
        }
    }

    fn active_in(&self, session: &[u16]) -> impl Iterator<Item = &AgentRow> {
        self.agents()
            .filter(move |row| row.active() && row.info.session_id == session)
    }

    pub(super) fn stopping(&self, session: &[u16]) -> bool {
        self.stops
            .get(session)
            .is_some_and(|lease| lease.strong_count() > 0)
    }

    pub fn stop_agent(&mut self, agent: &[u16]) -> Option<AgentStop> {
        let row = self.agent(agent).filter(|row| row.active())?;
        let session = row.info.session_id.clone();
        if self.active_in(&session).count() != 1 {
            return None;
        }
        self.reserve_stop(session)
    }

    /// Only an empty active roster permits deletion without a stop receipt.
    pub fn stop_session_agents(
        &mut self,
        project: &[u16],
        session: Text,
    ) -> Result<Option<AgentStop>, StopRefusal> {
        if project.is_empty() || session.is_empty() {
            return Err(StopRefusal::InvalidSession);
        }
        if self.stopping(&session) {
            return Err(StopRefusal::Busy);
        }
        if self
            .active_in(&session)
            .any(|row| row.info.project_hash != project)
        {
            return Err(StopRefusal::ForeignProject);
        }
        Ok(self.reserve_stop(session))
    }

    fn reserve_stop(&mut self, session: Text) -> Option<AgentStop> {
        self.stops.retain(|_, lease| lease.strong_count() > 0);
        if session.is_empty() || self.stopping(&session) {
            return None;
        }
        let members: Vec<_> = self
            .active_in(&session)
            .map(|row| (row.info.agent_id.clone(), row.generation))
            .collect();
        if members.is_empty() {
            return None;
        }
        let lease = Arc::new(());
        self.stops.insert(session.clone(), Arc::downgrade(&lease));
        Some(AgentStop {
            session,
            members,
            lease,
            admitted: None,
        })
    }
}

impl AgentStop {
    pub fn session(&self) -> &[u16] {
        &self.session
    }

    fn current(&self, sources: &SubagentSources) -> bool {
        sources
            .stops
            .get(&self.session)
            .is_some_and(|lease| lease.ptr_eq(&Arc::downgrade(&self.lease)))
            && sources
                .active_in(&self.session)
                .map(|row| (&row.info.agent_id, row.generation))
                .eq(self
                    .members
                    .iter()
                    .map(|(agent, generation)| (agent, *generation)))
    }

    /// PIDs correlate members of the census only. The effect still requires
    /// the retained native process descriptor and a fresh session check.
    pub fn admit(&mut self, sources: &SubagentSources, pids: Vec<u32>) -> bool {
        if self.admitted.is_some()
            || !self.current(sources)
            || pids.len() != self.members.len()
            || pids.first().is_none_or(|pid| *pid <= 1)
            || !pids.is_sorted_by(|a, b| a < b)
        {
            return false;
        }
        self.admitted = Some(pids);
        true
    }

    pub fn finish(self, sources: &mut SubagentSources, exited: &[u32]) -> Option<Vec<AgentRow>> {
        if self.admitted.as_deref()? != exited || !self.current(sources) {
            return None;
        }
        sources.stops.remove(&self.session);
        self.members
            .iter()
            .map(|(id, generation)| sources.complete_agent(id, *generation))
            .collect()
    }
}
