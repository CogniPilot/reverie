//! Terminal recordings owned by the Rust front. Handles live for one console generation.
use crate::terminal_startup::ClaudeStartup;
use reverie_contracts::terminal_lane_v1::{
    RecordingPart, RecordingReply, RecordingRequest, Refusal, RequestId,
};
use reverie_core::terminal_buffer::TerminalBuffer;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

mod startup;

// Like held tmux texts, replay snapshots have a bounded lifetime even if a caller disconnects.
const MAX_SNAPSHOTS: usize = 16;
const STREAM_QUEUE: usize = 64;
const DISPLAY_GRANTS: usize = 128;
const DISPLAY_GRANT_LIFETIME: Duration = Duration::from_secs(10);
const MAX_LIVE_WRITE_UNITS: usize = 8 * 1024 * 1024;
type Display = broadcast::Receiver<Arc<[u16]>>;

#[derive(Default)]
pub(super) struct Recordings(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    sequence: u64,
    recordings: HashMap<RequestId, Recording>,
    snapshots: VecDeque<(RequestId, TerminalBuffer)>,
    pending_displays: VecDeque<(RequestId, PendingDisplay)>,
}

struct PendingDisplay {
    recording: RequestId,
    output: Display,
    expires: Instant,
}

struct Recording {
    buffer: TerminalBuffer,
    max: usize,
    revision: u64,
    pending: Option<Write>,
    display: broadcast::Sender<Arc<[u16]>>,
    view: Option<RequestId>,
    wait_session: Option<Vec<u16>>,
    startup: ClaudeStartup<RequestId>,
}

struct Write {
    units: Vec<u16>,
    total: usize,
    mode: WriteMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WriteMode {
    Append,
    Replace,
    Live,
}

impl Recordings {
    pub(super) fn answer(
        &self,
        request: RecordingRequest,
        waits: &super::waits::WaitLane,
    ) -> Result<RecordingReply, Refusal> {
        let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        registry.answer(request, |session, id, units| {
            waits.observe_recording(session, id.get(), units)
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn with_tail<T>(
        &self,
        id: RequestId,
        units: usize,
        read: impl FnOnce(&[u16]) -> T,
    ) -> Result<T, Refusal> {
        let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(read(&registry.recording(id)?.buffer.tail(units)))
    }

    /// Bind the recording to the wait's session, then select history under the same
    /// lock that publishes output, so an append cannot pass an in-flight admission.
    pub(super) fn with_output_tail<T>(
        &self,
        id: RequestId,
        session: &[u16],
        units: usize,
        read: impl FnOnce(&[u16]) -> T,
    ) -> Result<T, Refusal> {
        let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let recording = registry.recording(id)?;
        let bound = recording
            .wait_session
            .get_or_insert_with(|| session.to_vec());
        if bound.as_slice() != session {
            return Err(Refusal::REPLACED);
        }
        Ok(read(&recording.buffer.tail(units)))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn append_display(&self, id: RequestId, text: &str, observed: impl FnOnce(&[u16])) {
        if text.is_empty() {
            return;
        }
        let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(recording) = registry.recording(id) {
            let units: Vec<u16> = text.encode_utf16().collect();
            recording.publish(false, &units);
            observed(&units);
        }
    }

    pub(super) fn take_snapshot(&self, id: RequestId) -> Option<TerminalBuffer> {
        let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = registry
            .snapshots
            .iter()
            .position(|(snapshot, _)| *snapshot == id)?;
        registry
            .snapshots
            .remove(at)
            .map(|(_, recording)| recording)
    }

    pub(super) fn subscribe(&self, id: RequestId) -> Option<Display> {
        let registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        registry
            .recordings
            .values()
            .find(|recording| recording.view == Some(id))
            .map(|recording| recording.display.subscribe())
    }

    pub(super) fn take_display(&self, id: RequestId) -> Option<Display> {
        let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = registry
            .pending_displays
            .iter()
            .position(|(grant, _)| *grant == id)?;
        let (_, pending) = registry.pending_displays.remove(at)?;
        (Instant::now() < pending.expires).then_some(pending.output)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn with_display<T>(
        &self,
        id: RequestId,
        use_view: impl FnOnce(RequestId) -> T,
    ) -> Option<T> {
        let registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        registry
            .recordings
            .iter()
            .find(|(_, recording)| recording.view == Some(id))
            .map(|(recording, _)| use_view(*recording))
    }
}

impl Registry {
    fn next_id(&mut self) -> Result<RequestId, Refusal> {
        let next = self.sequence.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
        let id = RequestId::try_new(next).ok_or(Refusal::UNAVAILABLE)?;
        self.sequence = next;
        Ok(id)
    }

    fn open(&mut self, max_units: u32, trim_units: u32) -> Result<RecordingReply, Refusal> {
        let id = self.next_id()?;
        let max = (max_units as usize).max(1);
        self.recordings.insert(
            id,
            Recording {
                buffer: TerminalBuffer::new(max, trim_units as usize),
                max,
                revision: 0,
                pending: None,
                display: broadcast::channel(STREAM_QUEUE).0,
                view: None,
                wait_session: None,
                startup: ClaudeStartup::default(),
            },
        );
        Ok(RecordingReply::Opened { id })
    }

    fn recording(&mut self, id: RequestId) -> Result<&mut Recording, Refusal> {
        self.recordings.get_mut(&id).ok_or(Refusal::REPLACED)
    }

    fn snapshot(&mut self, id: RequestId) -> Result<RecordingReply, Refusal> {
        let snapshot = self.recording(id)?.buffer.clone();
        let length = snapshot.len() as u64;
        let id = self.next_id()?;
        if self.snapshots.len() == MAX_SNAPSHOTS {
            self.snapshots.pop_front();
        }
        self.snapshots.push_back((id, snapshot));
        Ok(RecordingReply::Snapshot { id, length })
    }

    fn select_display(&mut self, id: RequestId) -> Result<RecordingReply, Refusal> {
        if let Some(view) = self.recording(id)?.view {
            return Ok(RecordingReply::Display { id: view });
        }
        let view = self.next_id()?;
        self.recording(id)?.view = Some(view);
        Ok(RecordingReply::Display { id: view })
    }

    fn prepare_display(&mut self, id: RequestId) -> Result<RecordingReply, Refusal> {
        let now = Instant::now();
        self.pending_displays
            .retain(|(_, pending)| now < pending.expires);
        if self.pending_displays.len() >= DISPLAY_GRANTS {
            return Err(Refusal::BUSY);
        }
        let output = self.recording(id)?.display.subscribe();
        let grant = self.next_id()?;
        self.pending_displays.push_back((
            grant,
            PendingDisplay {
                recording: id,
                output,
                expires: now + DISPLAY_GRANT_LIFETIME,
            },
        ));
        Ok(RecordingReply::PreparedDisplay { id: grant })
    }

    fn remove_display_grants(&mut self, id: RequestId) {
        self.pending_displays
            .retain(|(_, pending)| pending.recording != id);
    }

    fn answer(
        &mut self,
        request: RecordingRequest,
        observe: impl FnOnce(&[u16], RequestId, &[u16]),
    ) -> Result<RecordingReply, Refusal> {
        match request {
            RecordingRequest::Open {
                max_units,
                trim_units,
            } => self.open(max_units, trim_units),
            RecordingRequest::Close { id } => {
                self.recordings.remove(&id);
                self.remove_display_grants(id);
                Ok(RecordingReply::Done)
            }
            RecordingRequest::Size { id } => Ok(self.recording(id)?.size()),
            RecordingRequest::Read {
                id,
                offset,
                limit,
                revision,
            } => self.recording(id)?.read(offset, limit, revision),
            RecordingRequest::Snapshot { id } => self.snapshot(id),
            RecordingRequest::ReadSnapshot { id, offset } => {
                let (_, snapshot) = self
                    .snapshots
                    .iter()
                    .find(|(current, _)| *current == id)
                    .ok_or(Refusal::REPLACED)?;
                read(snapshot, offset, RecordingPart::MAX_UNITS)
            }
            RecordingRequest::CloseSnapshot { id } => {
                self.snapshots.retain(|(current, _)| *current != id);
                Ok(RecordingReply::Done)
            }
            RecordingRequest::Write {
                id,
                offset,
                total,
                replace,
                live,
                part,
            } => {
                let mode = match (replace, live) {
                    (false, false) => WriteMode::Append,
                    (true, false) => WriteMode::Replace,
                    (false, true) => WriteMode::Live,
                    (true, true) => return Err(Refusal::INVALID),
                };
                let recording = self.recording(id)?;
                let written = recording.write(offset, total, mode, part);
                if written.is_err() && recording.pending.is_none() {
                    recording.startup.changed();
                }
                if let Some(units) = written?
                    && let Some(session) = &recording.wait_session
                {
                    observe(session, id, &units);
                }
                Ok(RecordingReply::Done)
            }
            RecordingRequest::Clear { id } => {
                self.recording(id)?.clear();
                Ok(RecordingReply::Done)
            }
            RecordingRequest::ArmClaudeStartup { id } => self.arm_claude_startup(id),
            RecordingRequest::CancelClaudeStartup { id, attempt } => {
                self.recording(id)?.startup.cancel(&attempt);
                Ok(RecordingReply::Done)
            }
            RecordingRequest::RevokeDisplay { id } => {
                let recording = self.recording(id)?;
                recording.view = None;
                recording.display = broadcast::channel(STREAM_QUEUE).0;
                self.remove_display_grants(id);
                Ok(RecordingReply::Done)
            }
            RecordingRequest::SelectDisplay { id } => self.select_display(id),
            RecordingRequest::PrepareDisplay { id } => self.prepare_display(id),
        }
    }
}

impl Recording {
    fn changed(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.startup.changed();
    }

    fn clear(&mut self) {
        self.pending = None;
        self.buffer.clear();
        self.changed();
        self.notify(&[]);
    }

    fn size(&self) -> RecordingReply {
        RecordingReply::Size {
            length: self.buffer.len() as u64,
            revision: self.revision,
        }
    }

    fn read(&self, offset: u64, limit: u32, revision: u64) -> Result<RecordingReply, Refusal> {
        if revision != self.revision {
            return Err(Refusal::REPLACED);
        }
        read(
            &self.buffer,
            offset,
            (limit as usize).min(RecordingPart::MAX_UNITS),
        )
    }

    fn write(
        &mut self,
        offset: u64,
        total: u64,
        mode: WriteMode,
        part: RecordingPart,
    ) -> Result<Option<Vec<u16>>, Refusal> {
        let total = usize::try_from(total).map_err(|_| Refusal::INVALID)?;
        let offset = usize::try_from(offset).map_err(|_| Refusal::INVALID)?;
        let units = part.into_units();
        let end = offset.checked_add(units.len()).ok_or(Refusal::INVALID)?;
        let limit = if mode == WriteMode::Live {
            MAX_LIVE_WRITE_UNITS
        } else {
            self.max.saturating_add(1)
        };
        if end > total || total > limit {
            return Err(Refusal::INVALID);
        }
        if offset == 0 && end == total {
            self.pending = None;
            return Ok(self.publish_write(mode, units));
        }
        self.write_part(offset, total, mode, units)
    }

    fn write_part(
        &mut self,
        offset: usize,
        total: usize,
        mode: WriteMode,
        units: Vec<u16>,
    ) -> Result<Option<Vec<u16>>, Refusal> {
        if offset == 0 {
            self.pending = Some(Write { units, total, mode });
        } else {
            let Some(mut pending) = self.pending.take().filter(|write| {
                write.total == total && write.mode == mode && write.units.len() == offset
            }) else {
                return Err(Refusal::INVALID);
            };
            pending.units.extend(units);
            if pending.units.len() == total {
                return Ok(self.publish_write(mode, pending.units));
            } else {
                self.pending = Some(pending);
            }
        }
        Ok(None)
    }

    fn publish_write(&mut self, mode: WriteMode, units: Vec<u16>) -> Option<Vec<u16>> {
        // Retain the same display suffix for oversized chunks, while giving
        // the wait matcher the actual complete PTY chunk.
        let start = units.len().saturating_sub(self.max.saturating_add(1));
        self.publish(mode == WriteMode::Replace, &units[start..]);
        (mode == WriteMode::Live).then_some(units)
    }

    fn publish(&mut self, replace: bool, units: &[u16]) {
        if replace {
            self.buffer.replace(units);
        } else {
            self.buffer.append(units);
        }
        self.changed();
        self.notify(if replace { &[] } else { units });
    }

    fn notify(&self, units: &[u16]) {
        if self.display.receiver_count() != 0 {
            let _ = self.display.send(Arc::from(units));
        }
    }
}

fn read(buffer: &TerminalBuffer, offset: u64, limit: usize) -> Result<RecordingReply, Refusal> {
    let offset = usize::try_from(offset).map_err(|_| Refusal::INVALID)?;
    let part = RecordingPart::try_new(buffer.slice(offset, limit)).ok_or(Refusal::INVALID)?;
    Ok(RecordingReply::Read { part })
}

#[cfg(test)]
mod tests;
