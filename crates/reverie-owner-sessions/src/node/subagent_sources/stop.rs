//! Opaque roster reservation retained across the asynchronous process census.
use super::{OfficeAgentRow, OfficeSubagentSources};
use crate::node::queue_owned;
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{PromiseRaw, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::subagent_stop::{Census, Exits, Waiting};
use reverie_core::subagent_sources::AgentStop;

struct ScanStop(Option<AgentStop>);
struct WaitForExits(Option<Waiting>);

type Scan<'env> = Option<PromiseRaw<'env, Option<OfficeAgentCensus>>>;

fn scan(env: &Env, selected: Option<AgentStop>) -> Result<Scan<'_>> {
    selected
        .map(|stop| queue_owned(env, ScanStop(Some(stop))))
        .transpose()
}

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
    pub fn stop_agent<'env>(&mut self, env: &'env Env, id: Utf16String) -> Result<Scan<'env>> {
        scan(env, self.0.stop_agent(&id))
    }

    #[napi]
    pub fn stop_session_agents<'env>(
        &mut self,
        env: &'env Env,
        project: Utf16String,
        session: Utf16String,
    ) -> Result<Scan<'env>> {
        let selected = self
            .0
            .stop_session_agents(&project, session.to_vec())
            .map_err(|_| {
                Error::from_reason("Session cleanup required: subagent stop unavailable")
            })?;
        scan(env, selected)
    }

    #[napi]
    pub fn dispatch_agent_stop<'env>(
        &self,
        env: &'env Env,
        scan: &mut OfficeAgentCensus,
    ) -> Result<Option<PromiseRaw<'env, Option<OfficeAgentExits>>>> {
        scan.0
            .take()
            .and_then(|census| census.dispatch(&self.0))
            .map(|issued| queue_owned(env, WaitForExits(Some(issued))))
            .transpose()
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
