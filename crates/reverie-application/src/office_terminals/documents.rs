//! Complete documents cross bounded frames; committing an upload is never replayable.
#[cfg(test)]
mod tests;
use reverie_contracts::terminal_lane_v1::{
    Refusal, RequestId,
    document::{PART_UNITS, Transfer, TransferReply},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

enum Document<T> {
    Upload {
        total: usize,
        units: Vec<u16>,
        seen: Instant,
    },
    Download {
        units: Vec<u16>,
        returned: T,
    },
}

pub(crate) struct Documents<T> {
    next: u64,
    documents: HashMap<RequestId, Document<T>>,
}

impl<T> Default for Documents<T> {
    fn default() -> Self {
        Self {
            next: 0,
            documents: HashMap::new(),
        }
    }
}

pub(crate) struct Outcome<T> {
    pub(crate) reply: Result<TransferReply, Refusal>,
    pub(crate) abandoned: Option<T>,
}

impl<T> Documents<T> {
    pub(crate) fn read<Q: DeserializeOwned, S: Serialize>(
        &mut self,
        request: Transfer,
        dispatch: impl FnOnce(Q) -> Result<(S, T), Refusal>,
    ) -> Outcome<T> {
        let mut abandoned = None;
        let reply = self.run(request, dispatch, &mut abandoned);
        Outcome { reply, abandoned }
    }

    fn run<Q: DeserializeOwned, S: Serialize>(
        &mut self,
        request: Transfer,
        dispatch: impl FnOnce(Q) -> Result<(S, T), Refusal>,
        abandoned: &mut Option<T>,
    ) -> Result<TransferReply, Refusal> {
        match request {
            Transfer::Begin { units } => {
                if units > reverie_core::revision::JS_SAFE_MAX {
                    return Err(Refusal::INVALID);
                }
                let total = usize::try_from(units).map_err(|_| Refusal::INVALID)?;
                self.expire(Instant::now());
                let next = self.next.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
                let handle = RequestId::try_new(next).ok_or(Refusal::UNAVAILABLE)?;
                self.next = next;
                // An advertised size does not reserve memory before chunks arrive.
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
            Transfer::Commit { handle } => self.commit(handle, dispatch, abandoned),
            Transfer::Inspect { handle } => self.inspect(handle),
            Transfer::Part { handle, offset } => self.part(handle, offset),
            Transfer::Release { handle, accepted } => {
                *abandoned = self.release(handle, accepted);
                Ok(TransferReply::Released)
            }
        }
    }

    fn release(&mut self, handle: RequestId, accepted: bool) -> Option<T> {
        match self.documents.remove(&handle) {
            Some(Document::Download { returned, .. }) if !accepted => Some(returned),
            _ => None,
        }
    }

    fn expire(&mut self, now: Instant) {
        self.documents.retain(|_, document| !matches!(document,
            Document::Upload { seen, .. } if now.saturating_duration_since(*seen) >= Duration::from_secs(60)));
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

    fn commit<Q: DeserializeOwned, S: Serialize>(
        &mut self,
        handle: RequestId,
        dispatch: impl FnOnce(Q) -> Result<(S, T), Refusal>,
        abandoned: &mut Option<T>,
    ) -> Result<TransferReply, Refusal> {
        match self.documents.get(&handle) {
            Some(Document::Upload { total, units, .. }) if *total == units.len() => {}
            _ => return Err(Refusal::INVALID),
        }
        // The console knows this identity before any effect and can release an uncertain result.
        let Some(Document::Upload { units, .. }) = self.documents.remove(&handle) else {
            return Err(Refusal::INVALID);
        };
        let text = String::from_utf16(&units).map_err(|_| Refusal::INVALID)?;
        let request = serde_json::from_str(&text).map_err(|_| Refusal::INVALID)?;
        let (reply, returned) = dispatch(request)?;
        let text = match serde_json::to_string(&reply) {
            Ok(text) => text,
            Err(_) => {
                *abandoned = Some(returned);
                return Err(Refusal::UNKNOWN);
            }
        };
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

    fn inspect(&self, handle: RequestId) -> Result<TransferReply, Refusal> {
        let Some(Document::Download { units, .. }) = self.documents.get(&handle) else {
            return Err(Refusal::INVALID);
        };
        Ok(TransferReply::Download {
            handle,
            units: units.len() as u64,
        })
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }
    #[cfg(test)]
    pub(crate) fn contains_key(&self, handle: &RequestId) -> bool {
        self.documents.contains_key(handle)
    }
    #[cfg(test)]
    pub(crate) fn expire_for_test(&mut self, now: Instant) {
        self.expire(now);
    }
}
