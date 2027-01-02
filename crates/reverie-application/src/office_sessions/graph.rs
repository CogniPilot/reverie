//! A single thread retains original, non-Send graphs and their command receipts.
//! These construction views precede live publication: remaining controllers must
//! use these same originals before the console switches its active session owner.
mod change;
mod conversation;
mod creation;
mod environment;
mod memory;
mod tab;
#[cfg(test)]
mod tests;
mod usage;
use crate::office_terminals::documents::Documents;
use memory::Memory;
use reverie_contracts::terminal_lane_v1::{
    FRAME_DEADLINE, Refusal,
    document::{Transfer, TransferReply},
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
    thread,
};
use tokio::sync::oneshot;

const QUEUED: usize = 32;
type Result = std::result::Result<TransferReply, Refusal>;

pub struct GraphLane(SyncSender<Job>);
struct Job {
    request: Transfer,
    reply: Reply,
}
enum Reply {
    Synchronous(SyncSender<Result>),
    Asynchronous(oneshot::Sender<Result>),
}
impl Reply {
    fn send(self, result: Result) {
        match self {
            Self::Synchronous(sender) => {
                let _ = sender.send(result);
            }
            Self::Asynchronous(sender) => {
                let _ = sender.send(result);
            }
        }
    }
}

impl GraphLane {
    pub fn start() -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Job>(QUEUED);
        thread::Builder::new()
            .name("office-session-owner".into())
            .spawn(move || {
                // Construct inside the thread: the original Rc graph never crosses an executor.
                let mut memory = Memory::default();
                let mut documents = Documents::default();
                serve(receiver, |request| memory.read(&mut documents, request));
            })?;
        Ok(Self(sender))
    }

    fn offer(&self, request: Transfer, reply: Reply) -> std::result::Result<(), Refusal> {
        self.0
            .try_send(Job { request, reply })
            .map_err(|error| match error {
                TrySendError::Full(_) => Refusal::BUSY,
                TrySendError::Disconnected(_) => Refusal::UNAVAILABLE,
            })
    }

    pub fn read(&self, request: Transfer) -> Result {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.offer(request, Reply::Synchronous(sender))?;
        receiver
            .recv_timeout(FRAME_DEADLINE)
            .map_err(|_| Refusal::UNKNOWN)?
    }

    pub async fn read_async(&self, request: Transfer) -> Result {
        let (sender, receiver) = oneshot::channel();
        self.offer(request, Reply::Asynchronous(sender))?;
        tokio::time::timeout(FRAME_DEADLINE, receiver)
            .await
            .map_err(|_| Refusal::UNKNOWN)?
            .map_err(|_| Refusal::UNKNOWN)?
    }
}

fn serve(receiver: Receiver<Job>, mut read: impl FnMut(Transfer) -> Result) {
    let mut poisoned = false;
    while let Ok(job) = receiver.recv() {
        let result = if poisoned {
            Err(Refusal::UNAVAILABLE)
        } else {
            match catch_unwind(AssertUnwindSafe(|| read(job.request))) {
                Ok(result) => result,
                Err(_) => {
                    // Keep uncertain memory in custody, but never use or reconstruct it.
                    poisoned = true;
                    Err(Refusal::UNKNOWN)
                }
            }
        };
        // A canceled reader does not discard the original committed document or graph.
        job.reply.send(result);
    }
}
