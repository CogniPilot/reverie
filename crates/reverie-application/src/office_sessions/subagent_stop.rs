//! One reservation covers the census, dispatch and exit of the original roster.
//! Only the census and bounded exit wait leave the Office event loop.
use reverie_core::subagent_sources::{AgentRow, AgentStop, SubagentSources};
use reverie_host::subagent_processes::{SubagentProcess, scan};
use std::time::{Duration, Instant};

const EXIT_BUDGET: Duration = Duration::from_secs(1);

pub struct Census {
    stop: AgentStop,
    session: String,
    processes: Vec<SubagentProcess>,
}

pub struct Waiting {
    stop: AgentStop,
    issued: Vec<SubagentProcess>,
    deadline: Instant,
}

pub struct Exits {
    stop: AgentStop,
    exited: Vec<u32>,
}

impl Census {
    pub fn read(stop: AgentStop) -> Option<Self> {
        let session = String::from_utf16(stop.session()).ok()?;
        let processes = scan(std::slice::from_ref(&session)).ok()?;
        Some(Self {
            stop,
            session,
            processes,
        })
    }

    /// Run on the caller's admitted turn, without JavaScript callbacks between
    /// the roster check and dispatch. No process can be substituted by ID.
    pub fn dispatch(mut self, sources: &SubagentSources) -> Option<Waiting> {
        let session = &self.session;
        if !self
            .processes
            .iter()
            .all(|child| child.selected_for_stop(session))
        {
            return None;
        }
        let pids = self.processes.iter().map(SubagentProcess::pid).collect();
        if !self.stop.admit(sources, pids) {
            return None;
        }
        let deadline = Instant::now() + EXIT_BUDGET;
        let issued = self
            .processes
            .into_iter()
            .filter(|child| child.terminate(session))
            .collect();
        Some(Waiting {
            stop: self.stop,
            issued,
            deadline,
        })
    }
}

impl Waiting {
    /// Keep the lease even on partial dispatch. Every issued child shares the
    /// same deadline and is observed before the result can be consumed.
    pub fn confirm(self) -> Exits {
        let exited = self
            .issued
            .into_iter()
            .filter(|child| child.confirm_exit(self.deadline))
            .map(|child| child.pid())
            .collect();
        Exits {
            stop: self.stop,
            exited,
        }
    }
}

impl Exits {
    pub fn finish(self, sources: &mut SubagentSources) -> Option<Vec<AgentRow>> {
        self.stop.finish(sources, &self.exited)
    }
}
