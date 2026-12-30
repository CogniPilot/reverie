//! Opaque roster reservation retained across the asynchronous process census.
use super::{OfficeAgentRow, OfficeSubagentSources};
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::subagent_stop::{Census, Exits, Waiting};
use reverie_core::subagent_sources::AgentStop;

pub struct ScanStop(Option<AgentStop>);
pub struct WaitForExits(Option<Waiting>);

impl Task for ScanStop {
    type Output = Option<Census>;
    type JsValue = Option<OfficeAgentCensus>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(self.0.take().and_then(Census::read))
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        Ok(result.map(|scan| OfficeAgentCensus(Some(scan))))
    }
}

impl Task for WaitForExits {
    type Output = Option<Exits>;
    type JsValue = Option<OfficeAgentExits>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(self.0.take().map(Waiting::confirm))
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        Ok(result.map(|exits| OfficeAgentExits(Some(exits))))
    }
}

#[napi]
pub struct OfficeAgentCensus(Option<Census>);

#[napi]
impl OfficeAgentCensus {
    #[napi]
    pub fn close(&mut self) {
        self.0 = None;
    }
}

#[napi]
pub struct OfficeAgentExits(Option<Exits>);

#[napi]
impl OfficeAgentExits {
    #[napi]
    pub fn close(&mut self) {
        self.0 = None;
    }
}

#[napi]
impl OfficeSubagentSources {
    #[napi]
    pub fn stop_agent(&mut self, id: Utf16String) -> Option<AsyncTask<ScanStop>> {
        self.0
            .stop_agent(&id)
            .map(|stop| AsyncTask::new(ScanStop(Some(stop))))
    }

    #[napi]
    pub fn stop_session_agents(
        &mut self,
        project: Utf16String,
        session: Utf16String,
    ) -> Result<Option<AsyncTask<ScanStop>>> {
        self.0
            .stop_session_agents(&project, session.to_vec())
            .map(|selected| selected.map(|stop| AsyncTask::new(ScanStop(Some(stop)))))
            .map_err(|_| Error::from_reason("Session cleanup required: subagent stop unavailable"))
    }

    #[napi]
    pub fn dispatch_agent_stop(
        &self,
        scan: &mut OfficeAgentCensus,
    ) -> Option<AsyncTask<WaitForExits>> {
        let issued = scan.0.take()?.dispatch(&self.0)?;
        Some(AsyncTask::new(WaitForExits(Some(issued))))
    }

    #[napi]
    pub fn finish_agent_stop(
        &mut self,
        exits: &mut OfficeAgentExits,
    ) -> Option<Vec<OfficeAgentRow>> {
        let rows = exits.0.take()?.finish(&mut self.0)?;
        for row in &rows {
            self.2.done(row);
        }
        Some(rows.iter().map(Into::into).collect())
    }
}
