//! Observe append-only provider transcripts from the Office's admitted path.
pub mod claude_delivery;
pub mod claude_history;
pub mod claude_response;
pub mod claude_resume;
pub mod claude_selection;
pub mod claude_title;
pub mod codex_response;
pub mod codex_selection;
mod observations;
pub mod omp;
pub mod pane_response;
mod response_wire;

pub use observations::Observation;
use observations::Turn;
use reverie_host::transcript_file::{Identity, TranscriptFile};
use std::{io, path::PathBuf, time::Duration};
use tokio::task::{self, JoinError};

const READ_BYTES: u64 = 256 * 1024;
const POLL_EVERY: Duration = Duration::from_millis(200);

pub struct Transcript {
    path: PathBuf,
    identity: Option<Identity>,
    position: u64,
    pending: Vec<u8>,
    turn: Turn,
}

impl Transcript {
    /// Attach at the existing end. If the file has yet to appear, read it from the start.
    pub fn attach(path: PathBuf) -> Self {
        let original = TranscriptFile::open(&path).ok();
        Self {
            identity: original.as_ref().map(|file| file.identity),
            position: original.map_or(0, |file| file.length),
            path,
            pending: Vec::new(),
            turn: Turn::default(),
        }
    }

    /// Run one background observation at a time, without accumulating a delivery queue.
    pub async fn observe<Delivery>(
        mut self,
        mut publish: impl FnMut(Vec<Observation>) -> Delivery,
    ) -> Result<(), JoinError>
    where
        Delivery: Future<Output = bool> + Send,
    {
        let mut previous_error = None;
        let mut interval = tokio::time::interval(POLL_EVERY);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let (next, result) = task::spawn_blocking(move || {
                let result = self.scan();
                (self, result)
            })
            .await?;
            self = next;
            let events = changed(result, &mut previous_error);
            if !events.is_empty() && !publish(events).await {
                return Ok(());
            }
        }
    }

    fn scan(&mut self) -> io::Result<Vec<Observation>> {
        let mut file = match TranscriptFile::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        if self.identity != Some(file.identity) || file.length < self.position {
            self.identity = Some(file.identity);
            self.position = 0;
            self.pending.clear();
            self.turn = Turn::default();
        }
        if file.length == self.position {
            return Ok(Vec::new());
        }
        let bytes = file.read_at(self.position, READ_BYTES)?;
        self.position += bytes.len() as u64;
        let at_end = (bytes.len() as u64) < READ_BYTES || self.position == file.length;
        Ok(self.consume(&bytes, at_end))
    }

    fn consume(&mut self, bytes: &[u8], at_end: bool) -> Vec<Observation> {
        let mut events = Vec::new();
        for fragment in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.pending.extend_from_slice(fragment);
            if fragment.ends_with(b"\n") {
                self.turn.consume(&self.pending, &mut events);
                self.pending.clear();
            }
        }
        if at_end && !self.pending.is_empty() && self.turn.consume(&self.pending, &mut events) {
            self.pending.clear();
        }
        events
    }
}

fn changed(
    result: io::Result<Vec<Observation>>,
    previous_error: &mut Option<String>,
) -> Vec<Observation> {
    match result {
        Ok(events) => {
            *previous_error = None;
            events
        }
        Err(error) => {
            let message = error.to_string();
            if previous_error.as_ref() == Some(&message) {
                return Vec::new();
            }
            *previous_error = Some(message.clone());
            vec![Observation::ReadError(message)]
        }
    }
}

#[cfg(test)]
mod tests;
