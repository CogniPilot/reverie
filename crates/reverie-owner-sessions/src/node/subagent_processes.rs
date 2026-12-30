use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_host::subagent_processes::scan;

/// Liveness reporting grants no process handles or stop authority to the console.
#[napi(object, object_from_js = false)]
pub struct OfficeSubagentProcess {
    pub session: String,
    pub pid: u32,
}

#[napi]
pub fn office_scan_subagent_processes(sessions: Vec<String>) -> AsyncTask<ScanProcesses> {
    AsyncTask::new(ScanProcesses(sessions))
}

pub struct ScanProcesses(Vec<String>);

impl Task for ScanProcesses {
    type Output = Vec<OfficeSubagentProcess>;
    type JsValue = Vec<OfficeSubagentProcess>;

    fn compute(&mut self) -> Result<Self::Output> {
        let processes =
            scan(&self.0).map_err(|_| Error::from_reason("Process census unavailable"))?;
        Ok(self
            .0
            .drain(..)
            .filter_map(|session| {
                let pid = processes
                    .iter()
                    .find(|process| process.matches(&session))?
                    .pid();
                Some(OfficeSubagentProcess { session, pid })
            })
            .collect())
    }

    fn resolve(&mut self, _env: Env, processes: Self::Output) -> Result<Self::JsValue> {
        Ok(processes)
    }
}
