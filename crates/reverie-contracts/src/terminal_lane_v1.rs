//! The terminal lane between the Rust terminal owner and the paired console, version 1.
//!
//! The front gives its console child private sockets to the owner of terminal state. Each
//! frame is a four-byte big-endian length followed by one JSON document of at most
//! [`MAX_FRAME`] bytes, in both directions. Unknown fields are refused at every level.
//!
//! - The asynchronous lane ([`ASYNC_FD`]) carries commands and the event feed. The console
//!   sends a [`Request`] with an id of its choosing. The owner answers each one once, by id
//!   and in any order, and pushes [`Event`]s between answers.
//! - The synchronous lane ([`SYNC_FD`]) carries one [`Read`] at a time with the same framing and
//!   envelopes. The console blocks until the answer arrives, so the owner answers a read from
//!   memory and from bounded reads of its own host, and pushes nothing on this lane.
//!
//! - The published state (descriptor [`STATE_FD`]) is a file, not a socket: the owner writes
//!   what the console reads most into it and the console reads it in place. See [`State`].
//!
//! Every frame from the owner carries the owner's [`Generation`], a counter that advances
//! whenever something the console may have observed is replaced. A console drops an event
//! older than the newest answer it has read. That counter orders frames and says nothing
//! about one session: each session has its own generation, carried in its [`Registration`].
//! Data on this lane is never permission: the console decides who may ask.
//!
//! A lane ends only when its descriptor does. A frame that cannot be decoded is dropped, and
//! a reader that has lost its place in the stream finds it again: see [`Deframer`].
use reverie_core::revision::{Generation, JS_SAFE_MAX};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::borrow::Cow;

mod attachment;
pub mod document;
mod effects;
mod framing;
mod mux;
mod mux_input;
mod number;
mod recording;
mod registration;
pub mod run_summaries;
pub mod session_activity;
pub mod session_dialogs;
pub mod session_graph;
pub mod session_pane;
mod state;
mod stats;
#[cfg(test)]
mod tests;
mod waits;
pub use number::Number;

pub use attachment::{
    AttachmentBytes, AttachmentDisplayOptions, AttachmentInputOutcome, AttachmentInputTag,
    AttachmentOutput, AttachmentPolicy, AttachmentRead, AttachmentReply, AttachmentViewport,
};
pub use effects::{
    Effect, Effected, EndScope, Ended, Geometry, Held, History, Keys, LaunchCreated, MAX_PART,
    Newline, Outcome, PaneLiveness, Part, Process, Respawn, RespawnMode, Respawned, Text, Viewer,
    split,
};
pub use framing::{ASK, Deframer, FRAME_DEADLINE, MARK, Taken};
pub use mux::{Document, Exit, Flushed, Metadata, Mutation, Mux, Published, Reconciled, Repaired};
pub use mux_input::{MuxInputEnd, MuxInputRead, MuxInputReply};
pub use recording::{RecordingPart, RecordingReply, RecordingRequest};
pub use registration::{Registration, SessionId};
pub use state::{Header, MAX_DOCUMENT, SLOTS, STATE_ENVIRONMENT, STATE_FD, State};
pub use stats::{Interval, MAX_PANES, MuxName, Pane, PanePid, Panes, Row, Rows};
pub use waits::{
    AttachedSignalWait, HttpWaitGrant, HttpWaitIntent, MAX_WAIT_REPLIES, WaitEvidence, WaitHistory,
    WaitLimits, WaitRead, WaitReply, WaitRequest, WaitResult, WaitScope,
};

pub const VERSION: u8 = 1;
/// The largest JSON document either side sends.
pub const MAX_FRAME: usize = 64 * 1024;
/// The descriptor the console child inherits for the asynchronous lane.
pub const ASYNC_FD: i32 = 6;
/// Set to `1` in the console child's environment when [`ASYNC_FD`] is the lane.
pub const ASYNC_ENVIRONMENT: &str = "REVERIE_FRONT_TERMINALS";
/// The descriptor the console child inherits for the synchronous lane.
pub const SYNC_FD: i32 = 7;
/// Set to `1` in the console child's environment when [`SYNC_FD`] is the lane.
pub const SYNC_ENVIRONMENT: &str = "REVERIE_FRONT_TERMINAL_READS";

/// Chosen by the console; echoed by the owner. A JavaScript-safe positive integer.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct RequestId(u64);

impl RequestId {
    pub fn try_new(value: u64) -> Option<Self> {
        (1..=JS_SAFE_MAX).contains(&value).then_some(Self(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for RequestId {
    type Error = &'static str;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        Self::try_new(value).ok_or("terminal lane request id")
    }
}

impl From<RequestId> for u64 {
    fn from(id: RequestId) -> Self {
        id.0
    }
}

/// What the console asks of the owner.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    SessionGraph {
        request: document::Transfer,
    },
    /// Attach the owner of the terminal to an already registered tmux session.
    Attach {
        registration: Registration,
        truecolor: bool,
        cols: u16,
        rows: u16,
        #[serde(default)]
        display: AttachmentDisplayOptions,
    },
    /// End exactly the attachment named by its handle.
    EndAttachment {
        handle: RequestId,
    },
    /// Collect the outcome of the original write to this attachment.
    AttachmentInput {
        handle: RequestId,
        ticket: RequestId,
    },
    AttachmentInputFence {
        handle: RequestId,
        tag: Option<AttachmentInputTag>,
        #[serde(default)]
        recover: bool,
    },
    MuxInput {
        request: MuxInputRead,
    },
    /// Sample every live pane of the Office socket at this interval and push [`Event::Stats`].
    /// A second start replaces the first.
    StatsStart {
        interval_ms: Interval,
    },
    /// Stop the sampler. No statistics event follows the answer.
    StatsStop,
    /// One sample now, for these panes only.
    StatsRead {
        panes: Panes,
    },
    /// Compare the registry with the panes tmux has now: note each tracked session's pane,
    /// drop the sessions whose tmux session is gone and register each unknown Office session
    /// as `restored-NAME`. Nothing is typed, started or respawned.
    MuxReconcile,
    /// Wait for the saved file to hold the registry as it is now.
    MuxFlush,
    /// Repair the publication incident `expected_incident_id` of writer `writer_id`.
    MuxRepair {
        writer_id: String,
        expected_incident_id: String,
    },
    /// Read pane exits at this interval and push [`Event::PaneExits`] after each read.
    /// `None` stops the watcher.
    PaneExitsWatch {
        interval_ms: Option<Interval>,
    },
    /// One pane exit read now.
    PaneExitsRefresh,
    /// Match each registered session's mouse mode to its pane layout. `None` stops the watcher.
    MouseModeWatch {
        interval_ms: Option<Interval>,
    },
    /// Carry out one tmux effect and report what it came to.
    Tmux {
        effect: Effect,
    },
    /// Receive a waiter admitted on the synchronous lane.
    WaitCompletion {
        token: u32,
    },
    AwaitClaudeStartup {
        recording: RequestId,
        attempt: RequestId,
    },
    AwaitSessionDialog {
        handle: RequestId,
        deadline: u32,
    },
    AwaitSessionPaneDeadline {
        handle: RequestId,
        deadline: u32,
    },
    AwaitSessionProbe {
        handle: RequestId,
        probe: u32,
    },
    SessionPane {
        request: document::Transfer,
    },
}

/// What the console asks on the synchronous lane. The console is blocked until the answer
/// arrives, so nothing here may wait on the console or on work of unbounded length.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Read {
    SessionGraph {
        request: document::Transfer,
    },
    SessionPane {
        request: document::Transfer,
    },
    SessionDialogs {
        request: document::Transfer,
    },
    SessionActivity {
        request: session_activity::Request,
    },
    RunSummaries {
        request: run_summaries::Transfer,
    },
    /// What the owner holds for this console now: its generation and the running sampler.
    Status,
    Recording {
        request: RecordingRequest,
    },
    Wait {
        request: WaitRead,
    },
    ReserveInputWait {
        id: RequestId,
        scope: AttachedSignalWait,
    },
    ReserveReadWait {
        id: RequestId,
        grant: HttpWaitGrant,
    },
    Attachment {
        handle: RequestId,
        request: AttachmentRead,
    },
    AttachmentsReady,
    RegisterConnection {
        session_id: SessionId,
        client: Option<String>,
    },
    ReleaseConnection {
        session_id: SessionId,
        connection: RequestId,
    },
    CountConnections {
        session_id: SessionId,
    },
    /// Claim `session_id` for one create or respawn. Refused while another claim holds it.
    MuxBegin {
        session_id: SessionId,
    },
    /// Publish the launch already observed by the owner after the caller rechecks admission.
    MuxCreatePublish {
        mutation: Mutation,
    },
    /// Publish removal of the exact session whose claimed end is ready.
    MuxEndPublish {
        mutation: Mutation,
    },
    /// Give a claim back, whatever became of it.
    MuxRelease {
        mutation: Mutation,
    },
    /// Register `row` under its own session id, replacing any row of that id.
    MuxRegister {
        row: Document,
    },
    /// Replace the row of `registration` with `row`, which must keep its session id.
    MuxPut {
        registration: Registration,
        row: Document,
    },
    MuxRemove {
        registration: Registration,
    },
    /// Give back a paired console claim whose reply was lost. A front-owned deletion
    /// keeps its claim until its own guard releases it.
    MuxAbandon {
        session_id: SessionId,
    },
    /// Forget the exit recorded for a pane that is being replaced.
    PaneExitClear {
        mux_name: String,
    },
    /// Carry out one tmux effect while the console waits. It is bounded by the owner's own
    /// deadline for a tmux command and never waits on the console.
    Tmux {
        effect: Effect,
    },
}

/// One request of either lane: an [`Operation`] on the asynchronous lane, a [`Read`] on the
/// synchronous one.
#[derive(Debug, PartialEq)]
pub struct Request<O = Operation> {
    pub id: RequestId,
    pub operation: O,
}

/// Why a request frame was not served.
#[derive(Debug, PartialEq)]
pub enum Malformed {
    /// The envelope is not a version 1 request, so no id can be trusted: the lane ends.
    Frame,
    /// The envelope is sound and names an operation this owner does not serve, or one whose
    /// input is out of range. Refuse it by id and keep the lane.
    Operation(RequestId),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RequestWire {
    version: u8,
    id: RequestId,
    op: Box<RawValue>,
}

impl<O: DeserializeOwned + Serialize> Request<O> {
    pub fn decode(frame: &[u8]) -> Result<Self, Malformed> {
        let wire = serde_json::from_slice::<RequestWire>(frame)
            .ok()
            .filter(|wire| wire.version == VERSION)
            .ok_or(Malformed::Frame)?;
        let operation =
            serde_json::from_str(wire.op.get()).map_err(|_| Malformed::Operation(wire.id))?;
        Ok(Self {
            id: wire.id,
            operation,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, Oversize> {
        let op = serde_json::value::to_raw_value(&self.operation).map_err(|_| Oversize)?;
        bounded(&RequestWire {
            version: VERSION,
            id: self.id,
            op,
        })
    }
}

/// The owner's answer to a request it served.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Reply {
    SessionGraph {
        outcome: document::TransferReply,
    },
    SessionPane {
        outcome: document::TransferReply,
    },
    SessionPaneElapsed {
        elapsed: bool,
    },
    SessionProbe {
        outcome: session_pane::ProbePoll,
    },
    SessionDialogs {
        outcome: document::TransferReply,
    },
    SessionDialogElapsed {
        elapsed: bool,
    },
    SessionActivity {
        outcome: session_activity::Reply,
    },
    RunSummaries {
        outcome: run_summaries::TransferReply,
    },
    StatsStarted {
        interval_ms: Interval,
    },
    StatsStopped,
    Recording {
        outcome: RecordingReply,
    },
    ClaudeStartup {
        ready: bool,
    },
    Wait {
        outcome: WaitReply,
    },
    Attachment {
        outcome: AttachmentReply,
    },
    AttachmentInputFence {
        held: bool,
    },
    MuxInput {
        outcome: MuxInputReply,
    },
    AttachmentsReady {
        handles: Vec<RequestId>,
    },
    Connected {
        id: RequestId,
        replaced: Option<RequestId>,
    },
    ConnectionsFull,
    Connections {
        count: usize,
    },
    /// Only the asked panes the live socket confirmed by name and process id.
    Stats {
        rows: Rows,
    },
    /// The interval of the sampler this console started, when one is running.
    Status {
        sampling: Option<Interval>,
    },
    MuxBegun {
        mutation: Mutation,
    },
    MuxRegistered {
        registration: Registration,
    },
    /// A registry change with nothing to report: a put, a removal, a release, a cleared exit.
    MuxDone,
    MuxReconciled {
        result: Reconciled,
    },
    MuxFlushed {
        outcome: Flushed,
    },
    MuxRepaired {
        outcome: Repaired,
    },
    PaneExitsWatching {
        interval_ms: Option<Interval>,
    },
    PaneExitsRead,
    MouseModeWatching {
        interval_ms: Option<Interval>,
    },
    Tmux {
        outcome: Outcome,
    },
}

/// The owner's answer to a request it did not serve, as the HTTP status and text the console
/// may give its own caller.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "RefusalWire")]
pub struct Refusal {
    status: u16,
    error: Cow<'static, str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefusalWire {
    status: u16,
    error: String,
}

impl Refusal {
    pub const INVALID: Self = Self::fixed(400, "Invalid terminal request");
    /// The session a command names is no longer the registration its caller read.
    pub const REPLACED: Self = Self::fixed(409, "Terminal session was replaced");
    /// Another create or respawn holds the claim on this session id.
    pub const OWNED: Self = Self::fixed(409, "Another operation owns this terminal");
    /// A reconciliation the owner would not or could not complete. The console's route
    /// answered both with 500 when it read tmux itself.
    pub const RECONCILING: Self = Self::fixed(500, "Terminal reconciliation is busy");
    pub const UNVERIFIED: Self = Self::fixed(
        500,
        "Terminal reconciliation could not verify the saved session registry",
    );
    pub const BUSY: Self = Self::fixed(429, "Wait before trying again");
    pub const UNAVAILABLE: Self = Self::fixed(503, "Office terminals are unavailable");
    /// A request that may or may not have been carried out: its answer was lost with the thread
    /// that served it.
    pub const UNKNOWN: Self = Self::fixed(503, "Terminal request outcome is unknown");
    const MAX_ERROR: usize = 256;

    const fn fixed(status: u16, error: &'static str) -> Self {
        Self {
            status,
            error: Cow::Borrowed(error),
        }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn error(&self) -> &str {
        &self.error
    }
}

impl TryFrom<RefusalWire> for Refusal {
    type Error = &'static str;

    fn try_from(wire: RefusalWire) -> Result<Self, Self::Error> {
        if !(400..=599).contains(&wire.status) || wire.error.len() > Self::MAX_ERROR {
            return Err("terminal lane refusal");
        }
        Ok(Self {
            status: wire.status,
            error: Cow::Owned(wire.error),
        })
    }
}

/// What the owner pushes without being asked.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Event {
    /// One sample of every live pane. A pane without a row has no statistics now.
    Stats { rows: Rows },
    /// The status of the saved file's publication changed.
    MuxMetadata { status: Document },
    /// A pane exit read finished; the published state holds what it found.
    PaneExits,
    /// The owner ended a session on its own account; the published state names it.
    MuxEnded,
    /// At least one attached terminal has bytes or a terminal result to read.
    AttachmentReady,
}

/// One frame from the owner.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(try_from = "FrameWire")]
pub enum Frame {
    Reply {
        id: RequestId,
        generation: Generation,
        reply: Reply,
    },
    Refused {
        id: RequestId,
        generation: Generation,
        refusal: Refusal,
    },
    Event {
        generation: Generation,
        event: Event,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FrameWire {
    version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<RequestId>,
    generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply: Option<Reply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event: Option<Event>,
}

impl TryFrom<FrameWire> for Frame {
    type Error = &'static str;

    fn try_from(wire: FrameWire) -> Result<Self, Self::Error> {
        const SHAPE: &str = "terminal lane frame";
        if wire.version != VERSION {
            return Err(SHAPE);
        }
        let generation = Generation::try_new(wire.generation).map_err(|_| SHAPE)?;
        match (wire.id, wire.reply, wire.refused, wire.event) {
            (Some(id), Some(reply), None, None) => Ok(Self::Reply {
                id,
                generation,
                reply,
            }),
            (Some(id), None, Some(refusal), None) => Ok(Self::Refused {
                id,
                generation,
                refusal,
            }),
            (None, None, None, Some(event)) => Ok(Self::Event { generation, event }),
            _ => Err(SHAPE),
        }
    }
}

impl From<Frame> for FrameWire {
    fn from(frame: Frame) -> Self {
        let mut wire = Self {
            version: VERSION,
            id: None,
            generation: 0,
            reply: None,
            refused: None,
            event: None,
        };
        match frame {
            Frame::Reply {
                id,
                generation,
                reply,
            } => {
                (wire.id, wire.generation, wire.reply) = (Some(id), generation.get(), Some(reply));
            }
            Frame::Refused {
                id,
                generation,
                refusal,
            } => {
                (wire.id, wire.generation, wire.refused) =
                    (Some(id), generation.get(), Some(refusal));
            }
            Frame::Event { generation, event } => {
                (wire.generation, wire.event) = (generation.get(), Some(event));
            }
        }
        wire
    }
}

impl Frame {
    /// The frame that answers request `id`: the owner's reply, or its refusal.
    pub fn answered(id: RequestId, generation: Generation, reply: Result<Reply, Refusal>) -> Self {
        match reply {
            Ok(reply) => Self::Reply {
                id,
                generation,
                reply,
            },
            Err(refusal) => Self::Refused {
                id,
                generation,
                refusal,
            },
        }
    }

    pub fn decode(frame: &[u8]) -> Option<Self> {
        serde_json::from_slice(frame).ok()
    }

    pub fn encode(self) -> Result<Vec<u8>, Oversize> {
        bounded(&FrameWire::from(self))
    }
}

/// The document does not fit one frame.
#[derive(Debug, PartialEq)]
pub struct Oversize;

fn bounded(document: &impl Serialize) -> Result<Vec<u8>, Oversize> {
    serde_json::to_vec(document)
        .ok()
        .filter(|encoded| encoded.len() <= MAX_FRAME)
        .ok_or(Oversize)
}

/// The length prefix of a document, when it fits one frame.
pub fn prefix(document: &[u8]) -> Result<[u8; 4], Oversize> {
    u32::try_from(document.len())
        .ok()
        .filter(|_| (1..=MAX_FRAME).contains(&document.len()))
        .map(u32::to_be_bytes)
        .ok_or(Oversize)
}

/// The document length a prefix announces, when one frame may carry it.
pub fn announced(prefix: [u8; 4]) -> Result<usize, Oversize> {
    let length = u32::from_be_bytes(prefix) as usize;
    (1..=MAX_FRAME)
        .contains(&length)
        .then_some(length)
        .ok_or(Oversize)
}
