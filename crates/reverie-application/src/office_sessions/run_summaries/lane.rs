//! The front owns summaries and original handles; the console carries only opaque ids.
mod dispatch;
#[cfg(test)]
mod tests;

use super::{RunSummaries, RunSummary};
use reverie_contracts::terminal_lane_v1::{
    Refusal, RequestId,
    run_summaries::{PART_UNITS, Reply, Request, Transfer, TransferReply},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

enum Document {
    Upload {
        total: usize,
        units: Vec<u16>,
        seen: Instant,
    },
    Download {
        units: Vec<u16>,
        returned: Returned,
    },
}

enum Returned {
    None,
    Registry(RequestId),
    Run(RequestId),
}

#[derive(Default)]
pub struct SummaryLane {
    next: u64,
    owners: HashMap<RequestId, RunSummaries>,
    runs: HashMap<RequestId, RunSummary>,
    documents: HashMap<RequestId, Document>,
}

impl SummaryLane {
    fn issue(&mut self) -> Result<RequestId, Refusal> {
        let next = self.next.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
        let id = RequestId::try_new(next).ok_or(Refusal::UNAVAILABLE)?;
        self.next = next;
        Ok(id)
    }

    pub fn read(&mut self, request: Transfer) -> Result<TransferReply, Refusal> {
        match request {
            Transfer::Begin { units } => {
                if units > reverie_core::revision::JS_SAFE_MAX {
                    return Err(Refusal::INVALID);
                }
                let total = usize::try_from(units).map_err(|_| Refusal::INVALID)?;
                self.expire(Instant::now());
                let handle = self.issue()?;
                // Do not reserve attacker-selected memory before the actual chunks arrive.
                self.documents.insert(
                    handle,
                    Document::Upload {
                        total,
                        units: Vec::new(),
                        seen: Instant::now(),
                    },
                );
                Ok(TransferReply::Upload { handle })
            }
            Transfer::Append {
                handle,
                offset,
                units,
            } => self.append(handle, offset, units),
            Transfer::Commit { handle } => self.commit(handle),
            Transfer::Part { handle, offset } => self.part(handle, offset),
            Transfer::Release { handle, accepted } => Ok(self.release(handle, accepted)),
        }
    }

    fn release(&mut self, handle: RequestId, accepted: bool) -> TransferReply {
        let returned = match self.documents.remove(&handle) {
            Some(Document::Download { returned, .. }) if !accepted => returned,
            _ => return TransferReply::Released,
        };
        match returned {
            Returned::Registry(id) => {
                self.owners.remove(&id);
            }
            Returned::Run(id) => {
                self.runs.remove(&id);
            }
            Returned::None => {}
        }
        TransferReply::Released
    }

    fn expire(&mut self, now: Instant) {
        self.documents.retain(|_, document| {
            !matches!(document,
            Document::Upload { seen, .. }
                if now.saturating_duration_since(*seen) >= Duration::from_secs(60))
        });
    }

    fn append(
        &mut self,
        handle: RequestId,
        offset: u64,
        part: Vec<u16>,
    ) -> Result<TransferReply, Refusal> {
        let Some(Document::Upload { total, units, seen }) = self.documents.get_mut(&handle) else {
            return Err(Refusal::INVALID);
        };
        let offset = usize::try_from(offset).map_err(|_| Refusal::INVALID)?;
        if part.is_empty()
            || part.len() > PART_UNITS
            || offset != units.len()
            || units
                .len()
                .checked_add(part.len())
                .is_none_or(|end| end > *total)
        {
            return Err(Refusal::INVALID);
        }
        units.extend(part);
        *seen = Instant::now();
        Ok(TransferReply::Appended {
            units: units.len() as u64,
        })
    }

    fn commit(&mut self, handle: RequestId) -> Result<TransferReply, Refusal> {
        match self.documents.get(&handle) {
            Some(Document::Upload { total, units, .. }) if *total == units.len() => {}
            _ => return Err(Refusal::INVALID),
        }
        // The caller already knows this identity, including if the commit reply is lost.
        // Replacing the upload also makes a second commit incapable of replaying it.
        let Some(Document::Upload { units, .. }) = self.documents.remove(&handle) else {
            return Err(Refusal::INVALID);
        };
        let text = String::from_utf16(&units).map_err(|_| Refusal::INVALID)?;
        let request: Request = serde_json::from_str(&text).map_err(|_| Refusal::INVALID)?;
        let reply = self.dispatch(request)?;
        let returned = match &reply {
            Reply::Registry(id) => Returned::Registry(*id),
            Reply::Run(Some(id)) => Returned::Run(*id),
            _ => Returned::None,
        };
        let text = serde_json::to_string(&reply).map_err(|_| Refusal::UNKNOWN)?;
        let units: Vec<u16> = text.encode_utf16().collect();
        let count = units.len() as u64;
        self.documents
            .insert(handle, Document::Download { units, returned });
        Ok(TransferReply::Download {
            handle,
            units: count,
        })
    }

    fn part(&self, handle: RequestId, offset: u64) -> Result<TransferReply, Refusal> {
        let Some(Document::Download { units, .. }) = self.documents.get(&handle) else {
            return Err(Refusal::INVALID);
        };
        let offset = usize::try_from(offset).map_err(|_| Refusal::INVALID)?;
        let tail = units.get(offset..).ok_or(Refusal::INVALID)?;
        Ok(TransferReply::Part {
            units: tail.iter().take(PART_UNITS).copied().collect(),
        })
    }

    fn retain(&mut self, handle: RequestId, run: RunSummary) -> Reply {
        self.runs.insert(handle, run);
        Reply::Run(Some(handle))
    }
}
