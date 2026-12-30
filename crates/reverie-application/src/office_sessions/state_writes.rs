//! Reserve one turn before returning to a caller that may yield. The transfer
//! itself stays ordered even when the receiving tasks run out of order.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::oneshot;

#[derive(Default)]
enum Line {
    #[default]
    Idle,
    Writing(VecDeque<oneshot::Sender<Turn>>),
}

#[derive(Clone, Default)]
pub struct StateWrites(Arc<Mutex<Line>>);

#[must_use]
pub enum Admission {
    Now(Turn),
    Waiting(oneshot::Receiver<Turn>),
}

/// Only the current writer can release the next turn. No public ticket or
/// sequence number lets a delayed completion advance a different writer.
#[must_use]
pub struct Turn(Option<StateWrites>);

impl StateWrites {
    fn line(&self) -> MutexGuard<'_, Line> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self, line: &mut Line) -> Turn {
        *line = Line::Writing(VecDeque::new());
        Turn(Some(self.clone()))
    }

    /// An immediate flush, reset or import must never overtake a reservation.
    pub fn try_write(&self) -> Option<Turn> {
        let mut line = self.line();
        matches!(*line, Line::Idle).then(|| self.start(&mut line))
    }

    pub fn reserve(&self) -> Admission {
        let mut line = self.line();
        match &mut *line {
            Line::Idle => Admission::Now(self.start(&mut line)),
            Line::Writing(queue) => {
                let (send, receive) = oneshot::channel();
                queue.push_back(send);
                Admission::Waiting(receive)
            }
        }
    }

    pub fn pending(&self) -> usize {
        match &*self.line() {
            Line::Idle => 0,
            Line::Writing(queue) => 1 + queue.len(),
        }
    }

    pub fn owns(&self, turn: &Turn) -> bool {
        turn.0
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(&self.0, &owner.0))
    }

    fn successor(&self) -> Option<oneshot::Sender<Turn>> {
        let mut line = self.line();
        let Line::Writing(queue) = &mut *line else {
            return None;
        };
        let next = queue.pop_front();
        if next.is_none() {
            *line = Line::Idle;
        }
        next
    }
}

impl Turn {
    pub fn release(&mut self) {
        let Some(owner) = self.0.take() else {
            return;
        };
        // Wake outside the lock. A canceled receiver returns its unclaimed
        // turn, so retire that copy and continue without recursive drops.
        while let Some(send) = owner.successor() {
            let Err(mut canceled) = send.send(Self(Some(owner.clone()))) else {
                return;
            };
            canceled.0 = None;
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests;
