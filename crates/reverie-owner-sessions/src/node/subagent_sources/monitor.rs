use super::{OfficeAgentRow, OfficeSubagentSources};
use napi::{
    Status,
    bindgen_prelude::{Utf16String, spawn},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use napi_derive::napi;
use reverie_application::office_sessions::subagent_monitor::{Pass, Poll, Run};
use reverie_core::subagent_sources::{FileCheck, ProcessCheck};
use std::sync::{Arc, Weak};

// One queued callback per clock. A stalled console needs a fresh observation,
// never a backlog of delayed polls. A weak listener permits normal shutdown.
type Notify = ThreadsafeFunction<(), (), (), Status, false, true, 1>;

#[napi]
pub struct OfficeSubagentRun(Run, bool);

#[napi]
pub struct OfficeSubagentPass(Option<Arc<Pass>>);

#[napi]
pub struct OfficeAgentFileCheck(Option<FileCheck>, Weak<Pass>);

#[napi]
pub struct OfficeAgentProcessCheck(Option<ProcessCheck>, Weak<Pass>);

fn active(pass: &Weak<Pass>) -> bool {
    pass.upgrade().is_some_and(|pass| pass.current())
}

#[napi]
impl OfficeSubagentSources {
    #[napi]
    pub fn start_monitor(&mut self) -> Option<OfficeSubagentRun> {
        self.1.start().map(|run| OfficeSubagentRun(run, false))
    }

    #[napi(getter)]
    pub fn running(&self) -> bool {
        self.1.running()
    }

    #[napi]
    pub fn liveness_checks(&mut self, pass: &OfficeSubagentPass) -> Vec<OfficeAgentFileCheck> {
        let Some(pass) = pass
            .0
            .as_ref()
            .filter(|pass| self.1.owns(pass, Poll::Liveness))
        else {
            return Vec::new();
        };
        self.0
            .liveness_checks()
            .into_iter()
            .filter(|check| !self.2.changing(check.path()))
            .map(|check| OfficeAgentFileCheck(Some(check), Arc::downgrade(pass)))
            .collect()
    }

    #[napi]
    pub fn settle_liveness(
        &mut self,
        check: &mut OfficeAgentProcessCheck,
        pid: Option<u32>,
    ) -> Option<OfficeAgentRow> {
        let subject = check.0.take()?;
        if !active(&check.1) {
            return None;
        }
        let row = subject.settle(&mut self.0, pid)?;
        self.2.done(&row);
        Some((&row).into())
    }
}

#[napi]
impl OfficeSubagentRun {
    #[napi]
    pub fn listen(&mut self, directories: Notify, liveness: Notify) {
        if std::mem::replace(&mut self.1, true) {
            return;
        }
        for (poll, listener) in [(Poll::Directories, directories), (Poll::Liveness, liveness)] {
            drop(spawn(self.0.schedule(poll, move || {
                listener.call((), ThreadsafeFunctionCallMode::NonBlocking) != Status::Closing
            })));
        }
    }

    #[napi]
    pub fn scan(&mut self) -> Option<OfficeSubagentPass> {
        Some(OfficeSubagentPass(Some(Arc::new(
            self.0.claim(Poll::Directories)?,
        ))))
    }

    #[napi]
    pub fn check(&mut self) -> Option<OfficeSubagentPass> {
        Some(OfficeSubagentPass(Some(Arc::new(
            self.0.claim(Poll::Liveness)?,
        ))))
    }
}

#[napi]
impl OfficeSubagentPass {
    #[napi(getter)]
    pub fn current(&self) -> bool {
        self.0.as_deref().is_some_and(Pass::current)
    }

    #[napi]
    pub fn close(&mut self) {
        self.0 = None;
    }
}

#[napi]
impl OfficeAgentFileCheck {
    #[napi(getter)]
    pub fn path(&self) -> Option<Utf16String> {
        Some(self.0.as_ref()?.path().to_vec().into())
    }

    #[napi]
    pub fn check_process(
        &mut self,
        now: f64,
        modified: Option<f64>,
    ) -> Option<OfficeAgentProcessCheck> {
        let file = self.0.take()?;
        if !active(&self.1) {
            return None;
        }
        Some(OfficeAgentProcessCheck(
            Some(file.check_process(now, modified)?),
            self.1.clone(),
        ))
    }
}

#[napi]
impl OfficeAgentProcessCheck {
    #[napi(getter)]
    pub fn session_id(&self) -> Option<Utf16String> {
        Some(self.0.as_ref()?.session().to_vec().into())
    }
}
