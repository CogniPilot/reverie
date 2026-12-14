//! Recheck one tracked account at a time without blocking the browser request lane.
use crate::{
    owner_identity::{Reader, now_ms},
    owner_streams::{Binding, OwnerStreams},
};
use reverie_owner_sessions::{BrowserAccess, OfficeSessions};
use reverie_store::owner_account::office_identity::{OfficeIdentity, Role};
use std::{path::PathBuf, time::Duration};
use tokio::{sync::mpsc, task::JoinHandle, time::MissedTickBehavior};

const PROBE_INTERVAL: Duration = Duration::from_secs(2);

pub(super) struct ProbeTask {
    task: JoinHandle<()>,
    pub(super) results: mpsc::Receiver<Observation>,
}

pub(super) struct Observation {
    bindings: Vec<Binding>,
    identity: Option<OfficeIdentity>,
}

impl ProbeTask {
    pub(super) fn start(data: Option<PathBuf>, streams: OwnerStreams) -> Self {
        let (send, results) = mpsc::channel(1);
        let task = tokio::spawn(observe(data, streams, send));
        Self { task, results }
    }
}

async fn observe(data: Option<PathBuf>, streams: OwnerStreams, send: mpsc::Sender<Observation>) {
    // A stalled background read cannot occupy the HTTP reader's slot.
    let reader = Reader::new(data);
    let mut previous = String::new();
    let mut interval = tokio::time::interval(PROBE_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let bindings = streams.next_bindings(&previous);
        let Some(first) = bindings.first() else {
            continue;
        };
        previous = first.ticket.scope().to_owned();
        let identity = reader.read(previous.clone()).await.ok().flatten();
        if send.send(Observation { bindings, identity }).await.is_err() {
            break;
        }
    }
}

impl Drop for ProbeTask {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Observation {
    pub(super) fn apply(self, sessions: &mut OfficeSessions, streams: &OwnerStreams) {
        let now = now_ms();
        for binding in self.bindings {
            let current = self.identity.as_ref().is_some_and(|identity| {
                identity.role == Role::Owner
                    && matches!(
                        sessions.admit_browser(
                            &binding.ticket,
                            now,
                            identity.epoch,
                            identity.account_id,
                            identity.must_change,
                            false,
                        ),
                        Some(BrowserAccess::Full)
                    )
            });
            if !current {
                streams.close_binding(&binding);
            }
        }
    }
}
