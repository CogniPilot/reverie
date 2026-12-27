use napi::{Env, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_host::subagent_processes::{SubagentProcess, scan};

#[napi]
pub struct OfficeSubagentProcess {
    pid: u32,
    observation: Option<SubagentProcess>,
}

#[napi]
impl OfficeSubagentProcess {
    #[napi(getter)]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    #[napi]
    pub fn matches(&self, session: String) -> bool {
        self.observation
            .as_ref()
            .is_some_and(|process| process.matches(&session))
    }

    #[napi]
    pub fn terminate(&mut self, session: String) -> AsyncTask<ConfirmExit> {
        // Authorize and signal once on the original turn. Only the bounded
        // wait for the same process moves off the event loop.
        let sent = self
            .observation
            .take()
            .filter(|process| process.terminate(&session));
        AsyncTask::new(ConfirmExit(sent))
    }

    #[napi]
    pub fn close(&mut self) {
        self.observation = None;
    }
}

#[napi]
pub fn office_scan_subagent_processes(sessions: Vec<String>) -> AsyncTask<ScanProcesses> {
    AsyncTask::new(ScanProcesses(sessions))
}

pub struct ConfirmExit(Option<SubagentProcess>);

impl Task for ConfirmExit {
    type Output = bool;
    type JsValue = bool;

    fn compute(&mut self) -> Result<bool> {
        Ok(self.0.take().is_some_and(|process| process.confirm_exit()))
    }

    fn resolve(&mut self, _env: Env, exited: bool) -> Result<bool> {
        Ok(exited)
    }
}

pub struct ScanProcesses(Vec<String>);

impl Task for ScanProcesses {
    type Output = Vec<SubagentProcess>;
    type JsValue = Vec<OfficeSubagentProcess>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(scan(&self.0))
    }

    fn resolve(&mut self, _env: Env, processes: Self::Output) -> Result<Self::JsValue> {
        Ok(processes
            .into_iter()
            .map(|process| OfficeSubagentProcess {
                pid: process.pid(),
                observation: Some(process),
            })
            .collect())
    }
}
