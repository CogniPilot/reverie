//! Opaque roster reservation retained across the asynchronous process census.
use super::{OfficeAgentRow, OfficeSubagentSources};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::subagent_sources::AgentStop;

#[napi]
pub struct OfficeAgentStop(Option<AgentStop>);

#[napi]
impl OfficeAgentStop {
    #[napi(getter)]
    pub fn session_id(&self) -> Option<Utf16String> {
        Some(self.0.as_ref()?.session().to_vec().into())
    }

    #[napi]
    pub fn close(&mut self) {
        self.0 = None;
    }
}

#[napi]
impl OfficeSubagentSources {
    #[napi]
    pub fn stop_agent(&mut self, id: Utf16String) -> Option<OfficeAgentStop> {
        self.0
            .stop_agent(&id)
            .map(|stop| OfficeAgentStop(Some(stop)))
    }

    #[napi]
    pub fn stop_session_agents(
        &mut self,
        project: Utf16String,
        session: Utf16String,
    ) -> Option<OfficeAgentStop> {
        self.0
            .stop_session_agents(&project, session.to_vec())
            .map(|stop| OfficeAgentStop(Some(stop)))
    }

    #[napi]
    pub fn admit_agent_stop(&self, stop: &mut OfficeAgentStop, pids: Vec<u32>) -> bool {
        stop.0
            .as_mut()
            .is_some_and(|stop| stop.admit(&self.0, pids))
    }

    #[napi]
    pub fn finish_agent_stop(
        &mut self,
        stop: &mut OfficeAgentStop,
        exited: Vec<u32>,
    ) -> Option<Vec<OfficeAgentRow>> {
        let rows = stop.0.take()?.finish(&mut self.0, &exited)?;
        for row in &rows {
            self.2.done(row);
        }
        Some(rows.iter().map(Into::into).collect())
    }
}
