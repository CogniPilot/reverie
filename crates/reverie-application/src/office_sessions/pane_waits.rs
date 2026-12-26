//! Pane observations and the lifetime of local wait monitors.
use reverie_core::{session_terminal::input::InputObject, terminal_registry::MuxRegistration};
use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

const MAX_PANES: usize = 256;
const TTL: Duration = Duration::from_millis(750);
const POLL: Duration = Duration::from_secs(3);

#[derive(PartialEq)]
pub struct PaneSubject {
    pub session: InputObject,
    pub mux: InputObject,
    pub pane: Option<InputObject>,
    pub registration: Option<MuxRegistration>,
    pub name: String,
    pub pid: Option<i32>,
}

pub struct PaneReads<Key>(VecDeque<Read<Key>>);

struct Read<Key> {
    pane: Key,
    at: Instant,
    dead: bool,
}

impl<Key> Default for PaneReads<Key> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<Key: PartialEq> PaneReads<Key> {
    pub fn recent(&self, pane: &Key, now: Instant) -> Option<bool> {
        self.0
            .iter()
            .find(|read| read.pane == *pane && now.saturating_duration_since(read.at) < TTL)
            .map(|read| read.dead)
    }

    pub fn remember(&mut self, pane: Key, at: Instant, dead: bool) {
        if let Some(index) = self.0.iter().position(|read| read.pane == pane) {
            if self.0[index].at > at {
                return;
            }
            self.0.remove(index);
        }
        if self.0.len() == MAX_PANES {
            self.0.pop_front();
        }
        self.0.push_back(Read { pane, at, dead });
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneObservation {
    Pending,
    Exited,
    Retired,
}

#[derive(Clone, Default)]
pub struct PaneWatches(Arc<Mutex<Vec<Group>>>);

struct Group {
    key: PaneSubject,
    token: Arc<()>,
    ids: Vec<u32>,
    _lifetime: watch::Sender<()>,
}

pub struct WaitLease {
    owner: PaneWatches,
    token: Arc<()>,
    id: u32,
}

pub struct PaneMonitor {
    owner: PaneWatches,
    token: Arc<()>,
    lifetime: watch::Receiver<()>,
}

pub struct PaneEnd {
    pub ids: Vec<u32>,
    pub exited: bool,
}

impl PaneWatches {
    pub fn attach(&self, key: PaneSubject, id: u32) -> (WaitLease, Option<PaneMonitor>) {
        let mut groups = self.groups();
        let (token, monitor) = if let Some(group) = groups.iter_mut().find(|group| group.key == key)
        {
            group.ids.push(id);
            (Arc::clone(&group.token), None)
        } else {
            let token = Arc::new(());
            let (lifetime, live) = watch::channel(());
            groups.push(Group {
                key,
                token: Arc::clone(&token),
                ids: vec![id],
                _lifetime: lifetime,
            });
            let monitor = PaneMonitor {
                owner: self.clone(),
                token: Arc::clone(&token),
                lifetime: live,
            };
            (token, Some(monitor))
        };
        (
            WaitLease {
                owner: self.clone(),
                token,
                id,
            },
            monitor,
        )
    }

    pub fn count(&self) -> usize {
        self.groups().len()
    }

    pub fn clear(&self) {
        self.groups().clear();
    }

    fn release(&self, token: &Arc<()>, id: u32) {
        let mut groups = self.groups();
        let Some(index) = groups
            .iter()
            .position(|group| Arc::ptr_eq(token, &group.token))
        else {
            return;
        };
        groups[index].ids.retain(|&wait| wait != id);
        if groups[index].ids.is_empty() {
            groups.swap_remove(index);
        }
    }

    fn take(&self, token: &Arc<()>) -> Vec<u32> {
        let mut groups = self.groups();
        groups
            .iter()
            .position(|group| Arc::ptr_eq(token, &group.token))
            .map(|index| groups.swap_remove(index).ids)
            .unwrap_or_default()
    }

    fn groups(&self) -> MutexGuard<'_, Vec<Group>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for WaitLease {
    fn drop(&mut self) {
        self.owner.release(&self.token, self.id);
    }
}

impl PaneMonitor {
    pub async fn run<F>(mut self, mut read: impl FnMut() -> F) -> Option<PaneEnd>
    where
        F: Future<Output = PaneObservation>,
    {
        loop {
            tokio::select! {
                biased;
                _ = self.lifetime.changed() => return None,
                () = sleep(POLL) => {}
            }
            let observed = tokio::select! {
                biased;
                _ = self.lifetime.changed() => return None,
                value = async { read().await } => value,
            };
            if observed != PaneObservation::Pending {
                let ids = self.owner.take(&self.token);
                return Some(PaneEnd {
                    ids,
                    exited: observed == PaneObservation::Exited,
                });
            }
        }
    }
}

impl Drop for PaneMonitor {
    fn drop(&mut self) {
        self.owner.take(&self.token);
    }
}

#[cfg(test)]
mod tests;
