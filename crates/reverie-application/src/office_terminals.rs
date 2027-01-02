//! The Rust owner of Office terminal state.
//!
//! One [`OfficeTerminals`] per Office process answers the standalone Office's routes and,
//! under the paired front, the console's terminal lane
//! (`reverie_contracts::terminal_lane_v1`). Its tenants are process statistics and, when it
//! is given the Office data directory, the mux registry ([`mux`]): the sessions, the claims
//! on them, pane exits and the saved `mux-sessions.json`. Terminal output and input join it
//! as their console owners are deleted.
//!
//! Nothing here waits on the console. An answer comes from owner memory and from bounded tmux
//! and process-table reads, so a console blocked on the owner can never be what the owner is
//! waiting for. [`OfficeTerminals::read`] is not asynchronous at all: it serves the lane the
//! console blocks on, and a function that cannot await cannot wait for the console.
#[cfg(target_os = "linux")]
use reverie_contracts::terminal_lane_v1::{
    AttachedSignalWait, HttpWaitGrant, HttpWaitIntent, WaitHistory, WaitRequest,
};
use reverie_contracts::terminal_lane_v1::{
    Document, Event, Operation, Read, Refusal, Reply, RequestId, State,
};
use reverie_core::revision::Generation;
#[cfg(target_os = "linux")]
use reverie_core::session_waits::Capacity;
use reverie_core::terminal_buffer::TerminalBuffer;
use reverie_store::mux_metadata::queue::Status;
use std::{
    fs::File,
    io,
    path::Path,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
};
use tokio::sync::watch;

#[cfg(target_os = "linux")]
mod attachment;
pub(crate) mod documents;
mod effects;
pub mod metadata;
pub mod mux;
mod page;
mod recordings;
mod session_activity;
pub mod sessions;
mod statistics;
#[cfg(test)]
mod tests;
mod viewer;
#[cfg(target_os = "linux")]
mod wait_reservations;
mod waits;

#[cfg(target_os = "linux")]
use crate::office_sessions::waits::Admitted;
pub use effects::Effecting;
pub use statistics::{OfficeSocket, PaneHost, ProcessStatistics, live_rows};
pub use viewer::Evidence as ViewerEvidence;
#[cfg(target_os = "linux")]
pub use wait_reservations::WaitReservation;

/// The owner's counter of replaced registrations. Every lane frame carries its value, so the
/// console can drop an event that predates an answer it has already read.
struct Generations(Mutex<Generation>);

impl Generations {
    fn new() -> Self {
        Self(Mutex::new(
            Generation::try_new(1).expect("one is a generation"),
        ))
    }

    fn current(&self) -> Generation {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The counter's range outlasts any process; at its end the generation stops advancing.
    fn advance(&self) -> Generation {
        let mut current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *current = current.checked_next().unwrap_or(*current);
        *current
    }
}

/// The owner's answer, or its refusal, and the generation it was true at.
#[derive(Debug, PartialEq)]
pub struct Answer {
    pub generation: Generation,
    pub reply: Result<Reply, Refusal>,
}

#[derive(Clone)]
pub struct OfficeTerminals(Arc<Owner>);

struct Owner {
    generations: Arc<Generations>,
    statistics: ProcessStatistics,
    recordings: Arc<recordings::Recordings>,
    connections: std::sync::Mutex<reverie_core::terminal_connections::Registry>,
    summaries: Mutex<crate::office_sessions::run_summaries::lane::SummaryLane>,
    activity: Mutex<session_activity::SessionActivities>,
    dialog_documents: Mutex<session_activity::DialogDocuments>,
    pane_documents: Mutex<session_activity::PaneDocuments>,
    graph: OnceLock<crate::office_sessions::graph::GraphLane>,
    graph_start: Mutex<()>,
    waits: Arc<waits::WaitLane>,
    #[cfg(target_os = "linux")]
    input_waits: Arc<wait_reservations::WaitReservations<AttachedSignalWait>>,
    #[cfg(target_os = "linux")]
    read_waits: Arc<wait_reservations::WaitReservations<HttpWaitGrant>>,
    #[cfg(target_os = "linux")]
    attachments: attachment::Attachments,
    /// The mux registry, when this owner was given the Office data directory.
    mux: Option<mux::Mux>,
    /// Where the state the console reads in place is published, under the paired front.
    page: Option<page::StatePage>,
}

impl Owner {
    /// Publish the state as it is now. Every change the console can read in place ends here
    /// before the owner answers or announces it, so no answer or event is ahead of the page.
    fn publish(&self) {
        if let Some(page) = &self.page {
            page.publish(|| {
                State::new(self.generations.current(), self.statistics.interval())
                    .with_mux(self.mux.as_ref().and_then(mux::Mux::published))
            });
        }
    }

    /// Publish for an owner that may already be gone, as its own parts call back into it.
    fn publish_live(owner: &Weak<Self>) {
        if let Some(owner) = owner.upgrade() {
            owner.publish();
        }
    }
}

impl OfficeTerminals {
    /// The owner of the installed Office's tmux socket.
    pub fn installed() -> Self {
        Self::with_host(OfficeSocket::installed())
    }

    pub fn with_host(host: impl PaneHost) -> Self {
        Self::new(host, None, |_| Ok(None)).expect("an owner without a registry cannot fail")
    }

    /// An owner that also publishes its state into `page` for a console to read in place
    /// (`reverie_contracts::terminal_lane_v1::State`).
    pub fn publishing(host: impl PaneHost, page: File) -> Self {
        Self::new(host, Some(page), |_| Ok(None)).expect("an owner without a registry cannot fail")
    }

    /// An owner that also holds the mux registry saved in `saved`, restored as that file has
    /// it. Must be called inside a Tokio runtime.
    pub fn owning(
        host: impl PaneHost,
        page: Option<File>,
        saved: &Path,
        mux: impl mux::Host,
    ) -> io::Result<Self> {
        Self::new(host, page, |changed| {
            mux::Mux::restore(saved, mux, changed).map(Some)
        })
    }

    fn new(
        host: impl PaneHost,
        page: Option<File>,
        mux: impl FnOnce(Box<dyn Fn() + Send + Sync>) -> io::Result<Option<mux::Mux>>,
    ) -> io::Result<Self> {
        let generations = Arc::new(Generations::new());
        // The registry is restored before the owner exists and calls back into it after.
        let late = Arc::new(OnceLock::<Weak<Owner>>::new());
        let changed = {
            let late = late.clone();
            move || late.get().into_iter().for_each(Owner::publish_live)
        };
        let mux = mux(Box::new(changed))?;
        let owner = Arc::new_cyclic(|owner: &Weak<Owner>| {
            let owner = owner.clone();
            let changed = move || Owner::publish_live(&owner);
            let recordings = Arc::new(recordings::Recordings::default());
            let waits = Arc::new(waits::WaitLane::new());
            Owner {
                statistics: ProcessStatistics::new(host, generations.clone(), Arc::new(changed)),
                recordings: recordings.clone(),
                connections: std::sync::Mutex::default(),
                summaries: Mutex::default(),
                activity: Mutex::default(),
                dialog_documents: Mutex::default(),
                pane_documents: Mutex::default(),
                graph: OnceLock::new(),
                graph_start: Mutex::new(()),
                #[cfg(target_os = "linux")]
                attachments: attachment::Attachments::new(recordings, waits.clone()),
                #[cfg(target_os = "linux")]
                input_waits: Arc::default(),
                #[cfg(target_os = "linux")]
                read_waits: Arc::default(),
                waits,
                generations,
                mux,
                page: page.map(page::StatePage::new),
            }
        });
        let _ = late.set(Arc::downgrade(&owner));
        owner.publish();
        Ok(Self(owner))
    }

    pub fn generation(&self) -> Generation {
        self.0.generations.current()
    }

    pub fn statistics(&self) -> &ProcessStatistics {
        &self.0.statistics
    }

    pub fn stop_waits(&self) {
        self.0.waits.stop();
    }

    #[cfg(target_os = "linux")]
    fn check_wait_attachment(
        &self,
        attachment: Option<RequestId>,
        recording: RequestId,
        wait: &WaitRequest,
    ) -> Result<(), Refusal> {
        if let Some(attachment) = attachment
            && !self.0.attachments.wait_is_current(
                attachment,
                recording,
                &wait.session.clone().into_units(),
            )
        {
            return Err(Refusal::REPLACED);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn wait_attached_signal(
        &self,
        wait: AttachedSignalWait,
    ) -> Result<Result<Admitted, Capacity>, Refusal> {
        self.check_wait_attachment(Some(wait.attachment), wait.recording, &wait.wait)?;
        self.0.waits.admit_http_signal(
            wait.wait,
            wait.until,
            wait.current,
            wait.fresh,
            Some(wait.attachment),
        )
    }

    #[cfg(target_os = "linux")]
    fn admit_read_wait(&self, grant: HttpWaitGrant) -> Result<Result<Admitted, Capacity>, Refusal> {
        let HttpWaitGrant {
            attachment,
            recording,
            wait,
            intent,
            ..
        } = grant;
        self.check_wait_attachment(attachment, recording, &wait)?;
        match intent {
            HttpWaitIntent::Output {
                needle,
                nocase,
                history_units,
            } => self.0.waits.admit_recorded_output(
                wait,
                needle,
                nocase,
                WaitHistory {
                    recording,
                    units: history_units,
                },
                &self.0.recordings,
            ),
            HttpWaitIntent::Signal {
                until,
                current,
                fresh,
            } => self.0.recordings.with_tail(recording, 0, |_| {
                self.0
                    .waits
                    .admit_http_signal(wait, until, current, fresh, attachment)
            })?,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn begin_input_wait(&self) -> Option<WaitReservation<AttachedSignalWait>> {
        self.0.input_waits.begin()
    }

    #[cfg(target_os = "linux")]
    pub fn begin_read_wait(&self) -> Option<WaitReservation<HttpWaitGrant>> {
        self.0.read_waits.begin()
    }

    /// Consume a recording selected while the console authorized a paired HTTP request.
    pub fn take_recording_snapshot(&self, id: RequestId) -> Option<TerminalBuffer> {
        self.0.recordings.take_snapshot(id)
    }

    /// Subscribe to new terminal display text after the paired console has
    /// authorized the recording. An empty frame invalidates the display.
    pub fn subscribe_recording(
        &self,
        id: RequestId,
    ) -> Option<tokio::sync::broadcast::Receiver<Arc<[u16]>>> {
        self.0.recordings.subscribe(id)
    }

    /// Take the receiver prepared during the console's private WebSocket admission.
    pub fn take_display_grant(
        &self,
        id: RequestId,
    ) -> Option<tokio::sync::broadcast::Receiver<Arc<[u16]>>> {
        self.0.recordings.take_display(id)
    }

    /// Resize the exact live attachment after the console authorized its
    /// current display. Revocation and the effect are ordered by the owner.
    #[cfg(target_os = "linux")]
    pub async fn resize_view(
        &self,
        view: RequestId,
        handle: RequestId,
        cols: u16,
        rows: u16,
        viewport: reverie_contracts::terminal_lane_v1::AttachmentViewport,
        force: bool,
    ) -> Result<reverie_contracts::terminal_lane_v1::AttachmentReply, Refusal> {
        use reverie_contracts::terminal_lane_v1::AttachmentRead;
        self.0
            .attachments
            .resize_view(
                view,
                handle,
                AttachmentRead::Resize {
                    cols,
                    rows,
                    viewport,
                    force,
                },
            )
            .await
    }

    /// The mux registry, when this owner holds one.
    pub fn mux(&self) -> Option<&mux::Mux> {
        self.0.mux.as_ref()
    }

    #[cfg(target_os = "linux")]
    pub fn install_input_owner(
        &self,
        owner: Arc<reverie_store::terminal_receipts::InputOwner>,
    ) -> bool {
        self.0.attachments.install_input_owner(owner)
    }

    /// Serve one lane request. The caller has already decided who may ask.
    pub async fn answer(&self, operation: Operation) -> Answer {
        let statistics = &self.0.statistics;
        let reply = match operation {
            #[cfg(target_os = "linux")]
            Operation::Attach {
                registration,
                truecolor,
                cols,
                rows,
                display,
            } => {
                match (
                    &self.0.mux,
                    reverie_core::worker_launch::TerminalSize::try_new(cols, rows),
                ) {
                    (Some(mux), Ok(size)) => self
                        .0
                        .attachments
                        .open(mux, registration, size, truecolor, display)
                        .await
                        .map(|outcome| Reply::Attachment { outcome }),
                    (None, _) => Err(Refusal::UNAVAILABLE),
                    (_, Err(_)) => Err(Refusal::INVALID),
                }
            }
            #[cfg(target_os = "linux")]
            Operation::EndAttachment { handle } => self
                .0
                .attachments
                .end(handle)
                .await
                .map(|outcome| Reply::Attachment { outcome }),
            #[cfg(target_os = "linux")]
            Operation::AttachmentInput { handle, ticket } => Ok(Reply::Attachment {
                outcome: self.0.attachments.input_outcome(handle, ticket).await,
            }),
            #[cfg(target_os = "linux")]
            Operation::AttachmentInputFence {
                handle,
                tag,
                recover,
            } => self
                .0
                .attachments
                .input_fence(handle, tag, recover)
                .await
                .map(|held| Reply::AttachmentInputFence { held }),
            #[cfg(target_os = "linux")]
            Operation::MuxInput { request } => self
                .0
                .attachments
                .mux_input(request)
                .await
                .map(|outcome| Reply::MuxInput { outcome }),
            Operation::StatsStart { interval_ms } => {
                statistics.start(interval_ms);
                Ok(Reply::StatsStarted { interval_ms })
            }
            Operation::StatsStop => {
                statistics.stop();
                Ok(Reply::StatsStopped)
            }
            Operation::StatsRead { panes } => Ok(Reply::Stats {
                rows: statistics.read(&panes).await,
            }),
            Operation::WaitCompletion { token } => self.0.waits.complete(token).await,
            Operation::SessionPane { request } => self.pane_document(request),
            Operation::SessionGraph { request } => self.graph_document_async(request).await,
            Operation::AwaitSessionPaneDeadline { handle, deadline } => {
                session_activity::pane_deadline(&self.0.activity, handle, deadline)
                    .await
                    .map(|elapsed| Reply::SessionPaneElapsed { elapsed })
            }
            Operation::AwaitSessionProbe { handle, probe } => {
                session_activity::pane_probe(&self.0.activity, handle, probe)
                    .await
                    .map(|outcome| Reply::SessionProbe { outcome })
            }
            Operation::AwaitSessionDialog { handle, deadline } => {
                session_activity::wait_dialog(&self.0.activity, handle, deadline)
                    .await
                    .map(|elapsed| Reply::SessionDialogElapsed { elapsed })
            }
            Operation::AwaitClaudeStartup { recording, attempt } => self
                .0
                .recordings
                .await_claude_startup(recording, attempt)
                .await
                .map(|ready| Reply::ClaudeStartup { ready }),
            registry => match &self.0.mux {
                Some(mux) => registry_answer(mux, registry).await,
                None => Err(Refusal::UNAVAILABLE),
            },
        };
        self.observed_answer(reply)
    }

    /// Serve one read of the synchronous lane, on the caller's thread. It takes the owner's
    /// short memory locks and nothing else, so it returns while the Office runtime is busy or
    /// stalled, and while the console is blocked waiting for exactly this answer.
    pub fn read(&self, read: Read) -> Answer {
        let reply = match read {
            Read::SessionPane { request } => self.pane_document(request),
            Read::SessionGraph { request } => self.graph_document(request),
            Read::SessionDialogs { request } => session_activity::dialogs_answer(
                &self.0.dialog_documents,
                &self.0.activity,
                request,
            ),
            Read::SessionActivity { request } => {
                session_activity::answer(&self.0.activity, request)
            }
            Read::RunSummaries { request } => self
                .0
                .summaries
                .lock()
                .map_err(|_| Refusal::UNAVAILABLE)
                .and_then(|mut owner| owner.read(request))
                .map(|outcome| Reply::RunSummaries { outcome }),
            Read::Status => Ok(Reply::Status {
                sampling: self.0.statistics.interval(),
            }),
            Read::Recording { request } => self
                .0
                .recordings
                .answer(request, &self.0.waits)
                .map(|outcome| Reply::Recording { outcome }),
            Read::Wait { request } => self.0.waits.read(request, &self.0.recordings),
            #[cfg(target_os = "linux")]
            Read::ReserveInputWait { id, scope } => self
                .0
                .input_waits
                .reserve(id, scope, |scope| {
                    self.0
                        .waits
                        .arm_http_wait(self.wait_attached_signal(scope)?)
                })
                .map(|outcome| Reply::Wait { outcome }),
            #[cfg(target_os = "linux")]
            Read::ReserveReadWait { id, grant } => self
                .0
                .read_waits
                .reserve(id, grant, |grant| {
                    self.0.waits.arm_http_wait(self.admit_read_wait(grant)?)
                })
                .map(|outcome| Reply::Wait { outcome }),
            #[cfg(not(target_os = "linux"))]
            Read::ReserveInputWait { .. } | Read::ReserveReadWait { .. } => {
                Err(Refusal::UNAVAILABLE)
            }
            #[cfg(target_os = "linux")]
            Read::Attachment { handle, request } => self
                .0
                .attachments
                .read(handle, request)
                .map(|outcome| Reply::Attachment { outcome }),
            #[cfg(target_os = "linux")]
            Read::AttachmentsReady => Ok(Reply::AttachmentsReady {
                handles: self.0.attachments.pending(),
            }),
            Read::RegisterConnection { session_id, client } => {
                self.register_connection(session_id, client)
            }
            Read::ReleaseConnection {
                session_id,
                connection,
            } => Ok(self.release_connection(session_id, connection)),
            Read::CountConnections { session_id } => Ok(self.count_connections(session_id)),
            Read::Tmux { effect } => match &self.0.mux {
                Some(mux) => mux
                    .tmux_blocking(effect)
                    .map(|outcome| Reply::Tmux { outcome }),
                None => Err(Refusal::UNAVAILABLE),
            },
            registry => self
                .0
                .mux
                .as_ref()
                .and_then(|mux| mux.read(registry))
                .unwrap_or(Err(Refusal::UNAVAILABLE)),
        };
        self.observed_answer(reply)
    }

    fn observed_answer(&self, reply: Result<Reply, Refusal>) -> Answer {
        Answer {
            generation: self.generation(),
            reply,
        }
    }

    fn pane_document(
        &self,
        request: reverie_contracts::terminal_lane_v1::document::Transfer,
    ) -> Result<Reply, Refusal> {
        session_activity::panes_answer(&self.0.pane_documents, &self.0.activity, request)
    }

    fn graph(&self) -> Result<&crate::office_sessions::graph::GraphLane, Refusal> {
        if self.0.graph.get().is_none() {
            let _start = self
                .0
                .graph_start
                .lock()
                .map_err(|_| Refusal::UNAVAILABLE)?;
            if self.0.graph.get().is_none() {
                // Retry a failed spawn only before an owner exists. Never replace one
                // whose original graphs or receipts might already have changed.
                let lane = crate::office_sessions::graph::GraphLane::start()
                    .map_err(|_| Refusal::UNAVAILABLE)?;
                self.0.graph.set(lane).map_err(|_| Refusal::UNAVAILABLE)?;
            }
        }
        self.0.graph.get().ok_or(Refusal::UNAVAILABLE)
    }

    fn graph_document(
        &self,
        request: reverie_contracts::terminal_lane_v1::document::Transfer,
    ) -> Result<Reply, Refusal> {
        self.graph()?
            .read(request)
            .map(|outcome| Reply::SessionGraph { outcome })
    }

    async fn graph_document_async(
        &self,
        request: reverie_contracts::terminal_lane_v1::document::Transfer,
    ) -> Result<Reply, Refusal> {
        self.graph()?
            .read_async(request)
            .await
            .map(|outcome| Reply::SessionGraph { outcome })
    }

    fn release_connection(
        &self,
        session_id: reverie_contracts::terminal_lane_v1::SessionId,
        connection: RequestId,
    ) -> Reply {
        #[cfg(target_os = "linux")]
        self.0.attachments.release_desktop(&session_id, connection);
        let session = session_id.as_str().encode_utf16().collect::<Vec<_>>();
        let mut connections = self
            .0
            .connections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connections.unregister(&session, connection.get());
        Reply::Connections {
            count: connections.count(&session),
        }
    }

    fn count_connections(
        &self,
        session_id: reverie_contracts::terminal_lane_v1::SessionId,
    ) -> Reply {
        let session = session_id.as_str().encode_utf16().collect::<Vec<_>>();
        let connections = self
            .0
            .connections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Reply::Connections {
            count: connections.count(&session),
        }
    }

    fn register_connection(
        &self,
        session: reverie_contracts::terminal_lane_v1::SessionId,
        client: Option<String>,
    ) -> Result<Reply, Refusal> {
        let session = session.as_str().encode_utf16().collect();
        let client = client.map(|client| client.encode_utf16().collect());
        let mut connections = self
            .0
            .connections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(added) = connections.register(session, client) else {
            return Ok(Reply::ConnectionsFull);
        };
        Ok(Reply::Connected {
            id: RequestId::try_new(added.id).ok_or(Refusal::UNAVAILABLE)?,
            replaced: added.replaced.and_then(RequestId::try_new),
        })
    }

    /// What the owner pushes from now on. Each subscriber sees the newest of each kind only:
    /// one that reads slowly misses events and is never waited for.
    pub fn events(&self) -> Events {
        Events {
            generations: self.0.generations.clone(),
            statistics: self.0.statistics.feed(),
            #[cfg(target_os = "linux")]
            attachment: self.0.attachments.ready(),
            registry: self.0.mux.as_ref().map(|mux| Registry {
                notices: mux.notices(),
                noticed: None,
                exits: mux.exit_reads(),
                ends: mux.ends(),
            }),
        }
    }
}

/// The registry requests of the asynchronous lane.
async fn registry_answer(mux: &mux::Mux, operation: Operation) -> Result<Reply, Refusal> {
    match operation {
        Operation::MuxReconcile => mux
            .reconcile()
            .await
            .map(|result| Reply::MuxReconciled { result }),
        Operation::MuxFlush => Ok(Reply::MuxFlushed {
            outcome: mux.flush().await,
        }),
        Operation::MuxRepair {
            writer_id,
            expected_incident_id,
        } => Ok(Reply::MuxRepaired {
            outcome: mux.repair(&writer_id, &expected_incident_id).await,
        }),
        Operation::PaneExitsWatch { interval_ms } => {
            mux.watch_exits(interval_ms);
            Ok(Reply::PaneExitsWatching { interval_ms })
        }
        Operation::PaneExitsRefresh => {
            mux.refresh_exits().await;
            Ok(Reply::PaneExitsRead)
        }
        Operation::MouseModeWatch { interval_ms } => {
            mux.watch_mouse_mode(interval_ms);
            Ok(Reply::MouseModeWatching { interval_ms })
        }
        Operation::Tmux { effect } => mux
            .tmux(effect)
            .await
            .map(|outcome| Reply::Tmux { outcome }),
        Operation::StatsStart { .. }
        | Operation::StatsStop
        | Operation::StatsRead { .. }
        | Operation::WaitCompletion { .. }
        | Operation::AwaitClaudeStartup { .. }
        | Operation::AwaitSessionDialog { .. }
        | Operation::AwaitSessionPaneDeadline { .. }
        | Operation::AwaitSessionProbe { .. }
        | Operation::SessionPane { .. }
        | Operation::SessionGraph { .. }
        | Operation::Attach { .. }
        | Operation::EndAttachment { .. }
        | Operation::AttachmentInput { .. }
        | Operation::AttachmentInputFence { .. }
        | Operation::MuxInput { .. } => Err(Refusal::INVALID),
    }
}

struct Registry {
    notices: watch::Receiver<(Option<Status>, bool)>,
    /// The status last announced. The feed also wakes when a write starts or ends.
    noticed: Option<Status>,
    exits: watch::Receiver<u64>,
    ends: watch::Receiver<u64>,
}

impl Registry {
    /// The next registry event. Never returns once the registry is gone.
    async fn next(&mut self) -> Event {
        loop {
            tokio::select! {
                changed = self.notices.changed() => {
                    if changed.is_err() {
                        return std::future::pending().await;
                    }
                    let status = self.notices.borrow_and_update().0.clone();
                    if let Some(event) = self.notice(status) {
                        return event;
                    }
                }
                changed = self.exits.changed() => {
                    if changed.is_err() {
                        return std::future::pending().await;
                    }
                    self.exits.borrow_and_update();
                    return Event::PaneExits;
                }
                changed = self.ends.changed() => {
                    if changed.is_err() {
                        return std::future::pending().await;
                    }
                    self.ends.borrow_and_update();
                    return Event::MuxEnded;
                }
            }
        }
    }

    fn notice(&mut self, status: Option<Status>) -> Option<Event> {
        if status == self.noticed {
            return None;
        }
        self.noticed = status;
        let status = serde_json::to_string(self.noticed.as_ref()?).ok()?;
        Some(Event::MuxMetadata {
            status: Document::parse(status)?,
        })
    }
}

pub struct Events {
    generations: Arc<Generations>,
    statistics: watch::Receiver<Option<statistics::Sample>>,
    #[cfg(target_os = "linux")]
    attachment: watch::Receiver<()>,
    registry: Option<Registry>,
}

impl Events {
    /// The next event and the owner generation it was published at, or `None` once the owner
    /// is gone.
    pub async fn next(&mut self) -> Option<(Generation, Event)> {
        loop {
            let registry = async {
                match &mut self.registry {
                    Some(registry) => registry.next().await,
                    None => std::future::pending().await,
                }
            };
            #[cfg(target_os = "linux")]
            let attachment = self.attachment.changed();
            #[cfg(not(target_os = "linux"))]
            let attachment = std::future::pending::<Result<(), watch::error::RecvError>>();
            tokio::select! {
                changed = self.statistics.changed() => {
                    changed.ok()?;
                    if let Some((generation, rows)) = self.statistics.borrow_and_update().clone() {
                        return Some((generation, Event::Stats { rows }));
                    }
                }
                event = registry => return Some((self.generations.current(), event)),
                changed = attachment => {
                    changed.ok()?;
                    return Some((self.generations.current(), Event::AttachmentReady));
                }
            }
        }
    }
}
