//! Reading frames off a lane, and finding the place again after losing it.
//!
//! A lane's sockets are inherited once and cannot be reopened, so a lane has to survive
//! everything short of a closed descriptor. A frame that cannot be decoded is dropped and
//! costs only itself, because its length still says where the next frame begins. A length
//! that no frame may have means the reader has lost its place in the stream, and so does a
//! frame left unfinished past its deadline or a reader restarted in the middle of one.
//!
//! A side that has lost its place writes [`ASK`] between two of its own frames and discards
//! what it reads until it finds [`MARK`]. A side that reads [`ASK`] writes [`MARK`] between
//! two of its own frames; frames follow it. Both begin with four `0xFF` bytes, which no
//! frame contains: a length prefix begins with a zero byte and a JSON document is UTF-8.
//! An [`ASK`] can itself be lost in what the other side discards, so a side that is still
//! lost asks again. What was in flight when either side lost its place is unanswered: the
//! console fails those requests and repeats what it still wants.
use super::announced;
use std::time::{Duration, Instant};

/// "I have lost my place in what you send. Write [`MARK`] and continue after it."
pub const ASK: [u8; 5] = [0xFF, 0xFF, 0xFF, 0xFF, 1];
/// "Frames continue after this."
pub const MARK: [u8; 5] = [0xFF, 0xFF, 0xFF, 0xFF, 2];
/// How long a frame may stay unfinished before its reader counts its place as lost, and how
/// long a side that is still lost waits before it asks again.
pub const FRAME_DEADLINE: Duration = Duration::from_secs(2);

const SIGNAL: [u8; 4] = [0xFF; 4];

/// What a reader found at the head of what it has received.
#[derive(Debug, PartialEq)]
pub enum Taken {
    /// One whole document.
    Document(Vec<u8>),
    /// This reader has lost its place. It must write [`ASK`].
    Lost,
    /// The peer has lost its place in what this side sends. This side must write [`MARK`],
    /// and the peer may have missed anything sent before it.
    Asked,
    /// This reader found its place again. Frames follow.
    Found,
}

/// The bytes received on one direction of a lane and the reader's place in them.
#[derive(Debug, Default)]
pub struct Deframer {
    pending: Vec<u8>,
    lost: bool,
    /// When the unfinished frame at the head of `pending` began to arrive.
    began: Option<Instant>,
}

impl Deframer {
    /// A reader that starts in the middle of a stream, as one restarted on a lane in use.
    pub fn adrift() -> Self {
        Self {
            lost: true,
            ..Self::default()
        }
    }

    /// Where received bytes are appended.
    pub fn received(&mut self) -> &mut Vec<u8> {
        &mut self.pending
    }

    pub fn lost(&self) -> bool {
        self.lost
    }

    /// When this reader must be woken though nothing arrived: an unfinished frame becomes a
    /// lost place then. `None` while it waits between frames.
    pub fn deadline(&self) -> Option<Instant> {
        self.began.map(|began| began + FRAME_DEADLINE)
    }

    /// The next thing at the head of the received bytes, or `None` when more must arrive.
    /// Call it until it returns `None` after every read and after the deadline passes.
    pub fn take(&mut self, now: Instant) -> Option<Taken> {
        if self.lost {
            return self.search();
        }
        let taken = self.head();
        self.began = match taken {
            None if !self.pending.is_empty() => Some(self.began.unwrap_or(now)),
            _ => None,
        };
        if taken.is_none()
            && self
                .began
                .is_some_and(|began| now >= began + FRAME_DEADLINE)
        {
            self.began = None;
            self.lost = true;
            return Some(Taken::Lost);
        }
        taken
    }

    fn head(&mut self) -> Option<Taken> {
        loop {
            let head = *self.pending.first_chunk::<4>()?;
            if head != SIGNAL {
                return self.document(head);
            }
            let kind = *self.pending.get(SIGNAL.len())?;
            if kind != ASK[4] && kind != MARK[4] {
                return Some(self.lose());
            }
            self.pending.drain(..ASK.len());
            if kind == ASK[4] {
                return Some(Taken::Asked);
            }
            // A mark nobody here waits for: an answer to an ask already settled.
        }
    }

    fn document(&mut self, head: [u8; 4]) -> Option<Taken> {
        let Ok(length) = announced(head) else {
            return Some(self.lose());
        };
        if self.pending.len() < 4 + length {
            return None;
        }
        let rest = self.pending.split_off(4 + length);
        let document = std::mem::replace(&mut self.pending, rest).split_off(4);
        Some(Taken::Document(document))
    }

    fn lose(&mut self) -> Taken {
        self.lost = true;
        Taken::Lost
    }

    /// Discard up to the peer's mark. The peer's own ask is answered on the way.
    fn search(&mut self) -> Option<Taken> {
        loop {
            let Some(at) = self
                .pending
                .windows(SIGNAL.len())
                .position(|window| window == SIGNAL)
            else {
                // The tail may be the start of a signal.
                let keep = self.pending.len().min(SIGNAL.len() - 1);
                self.pending.drain(..self.pending.len() - keep);
                return None;
            };
            self.pending.drain(..at);
            let kind = *self.pending.get(SIGNAL.len())?;
            if kind == MARK[4] {
                self.pending.drain(..MARK.len());
                self.lost = false;
                return Some(Taken::Found);
            }
            if kind == ASK[4] {
                self.pending.drain(..ASK.len());
                return Some(Taken::Asked);
            }
            // Not a signal. A run of 0xFF longer than four ends in one that may be.
            let run = self
                .pending
                .iter()
                .take_while(|byte| **byte == 0xFF)
                .count();
            self.pending.drain(..(run - SIGNAL.len()).max(1));
        }
    }
}

#[cfg(test)]
mod tests;
