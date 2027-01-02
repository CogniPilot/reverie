//! The front owns summaries and original handles; the console carries only opaque ids.
mod dispatch;
#[cfg(test)]
mod tests;
use super::{RunSummaries, RunSummary};
use crate::office_terminals::documents::Documents;
use reverie_contracts::terminal_lane_v1::{
    Refusal, RequestId,
    run_summaries::{Reply, Request, Transfer, TransferReply},
};
use std::collections::HashMap;

enum Returned {
    None,
    Registry(RequestId),
    Run(RequestId),
}
#[derive(Default)]
pub struct SummaryLane {
    registry: SummaryRegistry,
    documents: Documents<Returned>,
}
#[derive(Default)]
struct SummaryRegistry {
    next: u64,
    owners: HashMap<RequestId, RunSummaries>,
    runs: HashMap<RequestId, RunSummary>,
}
impl SummaryLane {
    pub fn read(&mut self, request: Transfer) -> Result<TransferReply, Refusal> {
        let registry = &mut self.registry;
        let result = self.documents.read(request, |request: Request| {
            let reply = registry.dispatch(request)?;
            let returned = match &reply {
                Reply::Registry(id) => Returned::Registry(*id),
                Reply::Run(Some(id)) => Returned::Run(*id),
                _ => Returned::None,
            };
            Ok((reply, returned))
        });
        match result.abandoned {
            Some(Returned::Registry(id)) => {
                self.registry.owners.remove(&id);
            }
            Some(Returned::Run(id)) => {
                self.registry.runs.remove(&id);
            }
            Some(Returned::None) | None => {}
        }
        result.reply
    }
}
impl SummaryRegistry {
    fn issue(&mut self) -> Result<RequestId, Refusal> {
        let next = self.next.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
        let id = RequestId::try_new(next).ok_or(Refusal::UNAVAILABLE)?;
        self.next = next;
        Ok(id)
    }
    fn retain(&mut self, handle: RequestId, run: RunSummary) -> Reply {
        self.runs.insert(handle, run);
        Reply::Run(Some(handle))
    }
}
