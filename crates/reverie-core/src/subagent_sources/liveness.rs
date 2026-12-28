//! A process census is evidence only for transcripts unchanged since the
//! file check began. A write can preserve both the file length and mtime.
use super::{AgentRow, SubagentSources, Text};
use std::sync::Arc;

const RECENT_FILE_MS: f64 = 30_000.0;

pub struct FileCheck {
    path: Text,
    subject: ProcessCheck,
}

pub struct ProcessCheck {
    agent: Text,
    session: Text,
    generation: u32,
    claim: Arc<()>,
}

impl SubagentSources {
    /// An event is enough to revoke a pending census, even while a burst
    /// of writes is waiting for the debounced transcript read.
    pub fn notice_change(&mut self, path: &[u16]) {
        let Some(source) = self.sources.get(path) else {
            return;
        };
        if let Some(row) = self.agents.get_mut(&source.agent)
            && row.generation == source.generation
        {
            row.census = None;
        }
    }

    pub fn liveness_checks(&mut self) -> Vec<FileCheck> {
        self.agents
            .values_mut()
            .filter(|row| row.active())
            .filter(|row| {
                self.sources.get(&row.info.file_path).is_some_and(|source| {
                    source.generation == row.generation && source.read.is_none()
                })
            })
            .map(|row| {
                let claim = Arc::new(());
                row.census = Some(Arc::downgrade(&claim));
                FileCheck {
                    path: row.info.file_path.clone(),
                    subject: ProcessCheck {
                        agent: row.info.agent_id.clone(),
                        session: row.info.session_id.clone(),
                        generation: row.generation,
                        claim,
                    },
                }
            })
            .collect()
    }
}

impl FileCheck {
    pub fn path(&self) -> &[u16] {
        &self.path
    }

    /// A failed file read requires a process check, just like an old file.
    pub fn check_process(self, now: f64, modified: Option<f64>) -> Option<ProcessCheck> {
        if modified.is_some_and(|time| now - time < RECENT_FILE_MS) {
            return None;
        }
        Some(self.subject)
    }
}

impl ProcessCheck {
    pub fn session(&self) -> &[u16] {
        &self.session
    }

    /// Consume only a successful census. If the census fails, drop the
    /// check so an unknown outcome cannot be interpreted as a missing PID.
    pub fn settle(self, sources: &mut SubagentSources, pid: Option<u32>) -> Option<AgentRow> {
        let row = sources.agent_current_mut(&self.agent, self.generation)?;
        if !row.active() || !row.census.as_ref()?.ptr_eq(&Arc::downgrade(&self.claim)) {
            return None;
        }
        row.census = None;
        if let Some(pid) = pid {
            row.pid = Some(pid);
            return None;
        }
        sources.complete_agent(&self.agent, self.generation)
    }
}
