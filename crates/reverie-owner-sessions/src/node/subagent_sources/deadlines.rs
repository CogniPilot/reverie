//! The roster retires pending work together with each transcript. A queued
//! callback must still present the current ticket after its timer fires.
use super::OfficeSubagentSources;
use crate::node::OfficePaneDeadline;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::subagent_sources::AgentRow;
use std::{collections::HashMap, hash::Hash};
use tokio::sync::watch;

const FILE_DELAY_MS: u64 = 100;
const IDLE_DELAY_MS: u64 = 30_000;

struct Ticket {
    id: u32,
    _cancel: watch::Sender<()>,
}

#[derive(Default)]
pub(super) struct Pending {
    last: u32,
    files: HashMap<Vec<u16>, Ticket>,
    idle: HashMap<u32, Ticket>,
}

impl Pending {
    pub(super) fn changing(&self, path: &[u16]) -> bool {
        self.files.contains_key(path)
    }

    pub(super) fn clear(&mut self) {
        self.files.clear();
        self.idle.clear();
    }

    pub(super) fn retire(&mut self, row: &AgentRow) {
        self.files.remove(&row.info.file_path);
        self.done(row);
    }

    pub(super) fn done(&mut self, row: &AgentRow) {
        self.idle.remove(&row.generation);
    }

    fn arm(&mut self, delay: u64) -> Option<(Ticket, OfficePaneDeadline)> {
        self.last = self.last.checked_add(1)?;
        let (cancel, deadline) = OfficePaneDeadline::start(self.last, delay);
        Some((
            Ticket {
                id: self.last,
                _cancel: cancel,
            },
            deadline,
        ))
    }
}

fn take<K, Q>(pending: &mut HashMap<K, Ticket>, key: &Q, id: u32) -> bool
where
    K: Eq + Hash + std::borrow::Borrow<Q>,
    Q: Eq + Hash + ?Sized,
{
    if pending.get(key).is_none_or(|ticket| ticket.id != id) {
        return false;
    }
    pending.remove(key);
    true
}

#[napi]
impl OfficeSubagentSources {
    #[napi(getter)]
    pub fn pending_files(&self) -> u32 {
        self.2.files.len().try_into().unwrap_or(u32::MAX)
    }

    #[napi(getter)]
    pub fn pending_idle(&self) -> u32 {
        self.2.idle.len().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn schedule_change(&mut self, path: Utf16String) -> Option<OfficePaneDeadline> {
        if !self.1.running() {
            return None;
        }
        self.0.notice_change(&path);
        let (ticket, deadline) = self.2.arm(FILE_DELAY_MS)?;
        self.2.files.insert(path.to_vec(), ticket);
        Some(deadline)
    }

    #[napi]
    pub fn take_change(&mut self, path: Utf16String, id: u32) -> bool {
        take(&mut self.2.files, &path[..], id)
    }

    #[napi]
    pub fn schedule_idle(
        &mut self,
        agent: Utf16String,
        generation: u32,
    ) -> Option<OfficePaneDeadline> {
        let row = self.0.agent(&agent)?;
        if !self.1.running() || !row.active() || row.generation != generation {
            return None;
        }
        let (ticket, deadline) = self.2.arm(IDLE_DELAY_MS)?;
        self.2.idle.insert(generation, ticket);
        Some(deadline)
    }

    #[napi]
    pub fn finish_idle(&mut self, agent: Utf16String, generation: u32, id: u32) {
        if let Some(row) = self.0.agent_current_mut(&agent, generation)
            && take(&mut self.2.idle, &generation, id)
        {
            row.idle();
        }
    }
}
