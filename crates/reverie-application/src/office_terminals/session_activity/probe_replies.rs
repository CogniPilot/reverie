//! Transport retains an original verdict until its client acknowledges that result.
#[cfg(test)]
mod tests;
use reverie_contracts::terminal_lane_v1::{
    Refusal,
    session_pane::{ProbePoll, ProbeResult},
};
use std::{
    collections::{HashMap, hash_map::Entry},
    time::Duration,
};
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct ProbeReplies(HashMap<u32, watch::Sender<Option<ProbeResult>>>);
impl ProbeReplies {
    pub(super) fn start(&mut self, id: u32) -> Result<(), Refusal> {
        let Entry::Vacant(slot) = self.0.entry(id) else {
            return Err(Refusal::INVALID);
        };
        slot.insert(watch::channel(None).0);
        Ok(())
    }
    pub(super) fn settle(&mut self, id: u32, result: ProbeResult) {
        if let Some(sender) = self.0.get(&id) {
            let pending = sender.borrow().is_none();
            if pending {
                let _ = sender.send_replace(Some(result));
            }
        }
    }
    pub(super) fn release(&mut self, id: u32) {
        self.0.remove(&id);
    }
    pub(super) fn subscribe(&self, id: u32) -> Option<watch::Receiver<Option<ProbeResult>>> {
        self.0.get(&id).map(watch::Sender::subscribe)
    }
}

pub(super) async fn poll(receiver: Option<watch::Receiver<Option<ProbeResult>>>) -> ProbePoll {
    let Some(receiver) = receiver else {
        return ProbePoll::Complete {
            result: ProbeResult::Unknown,
        };
    };
    match tokio::time::timeout(Duration::from_secs(8), verdict(receiver)).await {
        Ok(result) => ProbePoll::Complete { result },
        Err(_) => ProbePoll::Pending,
    }
}

async fn verdict(mut receiver: watch::Receiver<Option<ProbeResult>>) -> ProbeResult {
    loop {
        let result = *receiver.borrow_and_update();
        if let Some(result) = result {
            return result;
        }
        if receiver.changed().await.is_err() {
            return ProbeResult::Unknown;
        }
    }
}
