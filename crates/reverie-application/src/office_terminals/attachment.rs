//! Lifecycle and bounded I/O of the Office's attached tmux clients.
mod display;
mod input;
mod mux_input;
mod sizing;
mod window;

use super::{mux::Mux, recordings::Recordings, sessions::Session, waits::WaitLane};
use display::Projection;
use reverie_contracts::{
    js_json::Value,
    terminal_lane_v1::{
        AttachmentDisplayOptions, AttachmentInputOutcome, AttachmentInputTag, AttachmentOutput,
        AttachmentRead, AttachmentReply, AttachmentViewport, MuxInputEnd, MuxInputRead,
        MuxInputReply, MuxName, Refusal, Registration, RequestId, SessionId,
    },
};
use reverie_core::{
    revision::Generation, session_terminal::sizing::Viewport, session_waits::HookSignal,
    worker_launch::TerminalSize,
};
use reverie_host::{
    terminal_pty::{AttachClient, AttachedTerminal, TerminalIo},
    tmux_observation,
};
use reverie_store::terminal_receipts::InputOwner;
use sizing::{Claims, Geometry};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval, timeout},
};

const MAX_ATTACHMENTS: usize = 256;
const OUTPUT_SLOTS: usize = 128;
// Two decoded strings, JSON escaping and mouse changes must fit on fd 7.
const OUTPUT_PART: usize = 4 * 1024;
const SCOPE_INTERVAL: Duration = Duration::from_millis(250);
const OPEN_ACK_TIMEOUT: Duration = Duration::from_secs(25);

pub(super) struct Attachments {
    state: Mutex<State>,
    ready: watch::Sender<()>,
    recordings: Arc<Recordings>,
    waits: Arc<WaitLane>,
    inputs: OnceLock<Arc<InputOwner>>,
}

impl Attachments {
    pub(super) fn new(recordings: Arc<Recordings>, waits: Arc<WaitLane>) -> Self {
        Self {
            state: Mutex::default(),
            ready: watch::channel(()).0,
            recordings,
            waits,
            inputs: OnceLock::new(),
        }
    }

    pub(super) fn install_input_owner(&self, owner: Arc<InputOwner>) -> bool {
        self.inputs.set(owner).is_ok()
    }
}

#[derive(Default)]
struct State {
    sequence: u64,
    clients: HashMap<RequestId, Entry>,
    reaped: VecDeque<RequestId>,
    sizing: HashMap<SessionId, (Generation, Arc<Claims>)>,
}

struct Entry {
    client: ClientIdentity,
    scope: Scope,
    terminal: Arc<TerminalIo>,
    input: input::Queue,
    mux_input: Option<Arc<mux_input::Active>>,
    output: mpsc::Receiver<AttachmentOutput>,
    display: Arc<Projection>,
    geometry: Geometry,
    sizing: Arc<Claims>,
    ended: watch::Receiver<Option<Ended>>,
    stop: watch::Sender<()>,
    claimed: watch::Sender<bool>,
}

struct ClientIdentity {
    pid: u32,
    tty: PathBuf,
}

#[derive(Clone, Copy)]
enum Ended {
    Exited(i32),
    Unconfirmed,
}

#[derive(Clone)]
struct Scope {
    mux: Mux,
    registration: Registration,
    target: Target,
    receipts: Option<Arc<InputOwner>>,
    input_epoch: Arc<Mutex<u64>>,
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    socket: String,
    name: MuxName,
    pane: i32,
    directory: PathBuf,
    born: Generation,
}

impl Target {
    fn from_session(session: &Session, socket: &str) -> Option<Self> {
        let row = &session.record;
        let Value::Number(pid) = row.get("pid")? else {
            return None;
        };
        if !(2.0..=f64::from(i32::MAX)).contains(pid) || pid.fract() != 0.0 {
            return None;
        }
        let external = ["docker", "remote"]
            .into_iter()
            .any(|key| matches!(row.get(key), Some(Value::Object(_))));
        let directory = if external {
            PathBuf::from("/tmp")
        } else {
            PathBuf::from(row.text("workingDir")?)
        };
        Some(Self {
            socket: socket.to_owned(),
            name: MuxName::parse(&row.text("muxName")?)?,
            pane: *pid as i32,
            directory,
            born: session.born,
        })
    }

    fn same_session(&self, other: &Self) -> bool {
        self.born == other.born
            && self.socket == other.socket
            && self.name == other.name
            && self.directory == other.directory
    }
}

impl Scope {
    fn input_epoch(&self) -> MutexGuard<'_, u64> {
        self.input_epoch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn current(&self) -> bool {
        self.available(true)
    }

    fn available(&self, allow_mutation: bool) -> bool {
        self.with_current(allow_mutation, |_| ()).is_some()
    }

    fn with_current<T>(&self, allow_mutation: bool, run: impl FnOnce(&Session) -> T) -> Option<T> {
        self.with_target(allow_mutation, |session, _| run(session))
    }

    fn with_target<T>(
        &self,
        allow_mutation: bool,
        run: impl FnOnce(&Session, Target) -> T,
    ) -> Option<T> {
        self.mux
            .with_attachment(
                &self.registration.session_id,
                |session, socket, mutating| {
                    if mutating && !allow_mutation {
                        return None;
                    }
                    let target = Target::from_session(session, socket)?;
                    self.target
                        .same_session(&target)
                        .then(|| run(session, target))
                },
            )
            .flatten()
    }
}

impl Attachments {
    pub(super) fn wait_is_current(
        &self,
        handle: RequestId,
        recording: RequestId,
        session: &[u16],
    ) -> bool {
        self.state().clients.get(&handle).is_some_and(|entry| {
            entry.ended.borrow().is_none()
                && entry.display.records(recording)
                && entry
                    .scope
                    .registration
                    .session_id
                    .as_str()
                    .encode_utf16()
                    .eq(session.iter().copied())
                && entry.scope.current()
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn ready(&self) -> watch::Receiver<()> {
        self.ready.subscribe()
    }

    pub(super) fn pending(&self) -> Vec<RequestId> {
        self.state()
            .clients
            .iter()
            .filter(|(_, entry)| !entry.output.is_empty() || entry.ended.borrow().is_some())
            .map(|(handle, _)| *handle)
            .collect()
    }

    pub(super) async fn open(
        &self,
        mux: &Mux,
        registration: Registration,
        size: TerminalSize,
        truecolor: bool,
        display: AttachmentDisplayOptions,
    ) -> Result<AttachmentReply, Refusal> {
        let target = mux
            .with_attach_session(&registration, Target::from_session)
            .flatten()
            .ok_or(Refusal::REPLACED)?;
        if tmux_observation::active_pane_pid(&target.socket, target.name.as_str()).await
            != Some(target.pane)
        {
            return Err(Refusal::REPLACED);
        }
        let size = tmux_observation::prepare_viewer_window(&target.socket, target.name.as_str())
            .await
            .and_then(|size| {
                TerminalSize::try_new(size.cols.try_into().ok()?, size.rows.try_into().ok()?).ok()
            })
            .unwrap_or(size);
        if tmux_observation::active_pane_pid(&target.socket, target.name.as_str()).await
            != Some(target.pane)
        {
            return Err(Refusal::REPLACED);
        }
        if let Some(owner) = self.inputs.get() {
            input::recover_previous(owner, &registration, &target.socket).await;
        }
        self.start(
            Scope {
                mux: mux.clone(),
                registration,
                target,
                receipts: self.inputs.get().cloned(),
                input_epoch: Arc::new(Mutex::new(0)),
            },
            size,
            truecolor,
            display,
        )
    }

    fn start(
        &self,
        scope: Scope,
        size: TerminalSize,
        truecolor: bool,
        display: AttachmentDisplayOptions,
    ) -> Result<AttachmentReply, Refusal> {
        let mut state = self.state();
        state.retire_closed(&scope.registration);
        if state
            .clients
            .values()
            .any(|entry| entry.scope.registration.session_id == scope.registration.session_id)
        {
            return Err(Refusal::OWNED);
        }
        if state.clients.len() == MAX_ATTACHMENTS {
            return Err(Refusal::BUSY);
        }
        let handle = RequestId::try_new(state.sequence.checked_add(1).ok_or(Refusal::UNAVAILABLE)?)
            .ok_or(Refusal::UNAVAILABLE)?;
        let client = spawn(&scope, size, truecolor)?;
        let pid = client.pid().ok_or(Refusal::UNAVAILABLE)?;
        let identity = ClientIdentity {
            pid,
            tty: client.tty().to_path_buf(),
        };
        let tty = identity
            .tty
            .to_str()
            .ok_or(Refusal::UNAVAILABLE)?
            .to_owned();
        let sizing = state.claims(&scope);
        let projection = Arc::new(Projection::new(
            self.recordings.clone(),
            display,
            self.waits.clone(),
            &scope.registration.session_id,
        ));
        let entry = Entry::start(
            scope,
            client,
            self.ready.clone(),
            identity,
            size,
            sizing,
            projection,
        );
        state.sequence = handle.get();
        state.clients.insert(handle, entry);
        Ok(AttachmentReply::Opened {
            handle,
            pid,
            tty,
            cols: size.cols(),
            rows: size.rows(),
        })
    }

    pub(super) async fn resize_view(
        &self,
        view: RequestId,
        handle: RequestId,
        request: AttachmentRead,
    ) -> Result<AttachmentReply, Refusal> {
        let (reply, pending) = self
            .recordings
            .with_display(view, |recording| {
                let mut state = self.state();
                let entry = state
                    .clients
                    .get_mut(&handle)
                    .filter(|entry| entry.display.records(recording))
                    .ok_or(Refusal::REPLACED)?;
                let reply = entry.read(request, Some(view))?;
                Ok::<_, Refusal>((reply, entry.geometry.window.pending()))
            })
            .ok_or(Refusal::REPLACED)??;
        if let Some(confirmation) = pending {
            confirmation.wait().await?;
        }
        Ok(reply)
    }

    pub(super) fn read(
        &self,
        handle: RequestId,
        request: AttachmentRead,
    ) -> Result<AttachmentReply, Refusal> {
        let mut state = self.state();
        let entry = state.clients.get_mut(&handle).ok_or(Refusal::REPLACED)?;
        if let AttachmentRead::NotifyHook { signal } = request {
            return entry.notify_hook(&self.waits, handle, signal);
        }
        let fence_hooks = request == AttachmentRead::FenceInput && entry.scope.current();
        let answer = entry.read(request, None);
        if fence_hooks && answer.is_ok() {
            let id = entry.scope.registration.session_id.as_str();
            self.waits
                .fence_hooks(&id.encode_utf16().collect::<Vec<_>>(), handle.get());
        }
        if matches!(answer, Ok(AttachmentReply::Exited { .. })) {
            state.confirm_end(handle);
        }
        answer
    }

    pub(super) async fn end(&self, handle: RequestId) -> Result<AttachmentReply, Refusal> {
        let mut ended = {
            let state = self.state();
            if state.reaped.contains(&handle) {
                return Ok(AttachmentReply::Accepted);
            }
            let entry = state.clients.get(&handle).ok_or(Refusal::REPLACED)?;
            entry.stop.send_replace(());
            entry.ended.clone()
        };
        let result = *ended
            .wait_for(Option::is_some)
            .await
            .map_err(|_| Refusal::UNKNOWN)?;
        match result {
            Some(Ended::Exited(_)) => {
                self.state().confirm_end(handle);
                Ok(AttachmentReply::Accepted)
            }
            _ => Err(Refusal::UNKNOWN),
        }
    }

    pub(super) fn release_desktop(&self, session: &SessionId, connection: RequestId) {
        if let Some((_, claims)) = self.state().sizing.get(session) {
            claims.connected(connection.get(), false);
        }
    }

    pub(super) async fn input_outcome(
        &self,
        handle: RequestId,
        ticket: RequestId,
    ) -> AttachmentReply {
        let result = self
            .state()
            .clients
            .get_mut(&handle)
            .and_then(|entry| entry.input.take(ticket));
        let outcome = match result {
            Some(result) => result.await.unwrap_or(AttachmentInputOutcome::Unconfirmed),
            None => AttachmentInputOutcome::Unconfirmed,
        };
        AttachmentReply::InputSettled { outcome }
    }

    pub(super) async fn input_fence(
        &self,
        handle: RequestId,
        tag: Option<AttachmentInputTag>,
        recover: bool,
    ) -> Result<bool, Refusal> {
        let tag = tag.map(input::parse_tag).transpose()?;
        let scope = self
            .state()
            .clients
            .get(&handle)
            .filter(|entry| entry.scope.current())
            .map(|entry| entry.scope.clone())
            .ok_or(Refusal::REPLACED)?;
        let Some(owner) = self.inputs.get().cloned() else {
            return Ok(false);
        };
        let id = scope.registration.session_id.clone();
        if recover {
            input::recover_previous(&owner, &scope.registration, &scope.target.socket).await;
        }
        tokio::task::spawn_blocking(move || owner.attachment_input_held(id.as_str(), tag.as_ref()))
            .await
            .map_err(|_| Refusal::UNAVAILABLE)?
            .map_err(|_| Refusal::UNAVAILABLE)
    }

    pub(super) async fn mux_input(&self, request: MuxInputRead) -> Result<MuxInputReply, Refusal> {
        match request {
            MuxInputRead::Begin {
                handle,
                tag,
                expect_enter,
            } => {
                let Ok(tag) = input::parse_tag(tag) else {
                    return Ok(MuxInputReply::Refused);
                };
                self.begin_mux_input(handle, mux_input::Intent::Tagged(tag), expect_enter)
                    .await
            }
            MuxInputRead::BeginInternal {
                handle,
                fingerprint,
                expect_enter,
            } => {
                if !reverie_contracts::terminal_api::valid_input_fingerprint(&fingerprint) {
                    return Ok(MuxInputReply::Refused);
                }
                self.begin_mux_input(
                    handle,
                    mux_input::Intent::Internal(fingerprint),
                    expect_enter,
                )
                .await
            }
            MuxInputRead::Retry { handle, ticket } => {
                let previous = self.mux_receipt(handle, &ticket)?;
                let next = previous.retry().await;
                Ok(self.publish_mux_receipt(handle, next).await)
            }
            MuxInputRead::Key {
                handle,
                ticket,
                keys,
            } => self.mux_receipt(handle, &ticket)?.key(keys).await,
            MuxInputRead::Newline {
                handle,
                ticket,
                chord,
            } => self.mux_receipt(handle, &ticket)?.newline(chord).await,
            MuxInputRead::CopyDecision {
                handle,
                ticket,
                screen,
                selection,
            } => {
                self.mux_receipt(handle, &ticket)?
                    .copy_decision(&screen, &selection)
                    .await
            }
            MuxInputRead::Finish {
                handle,
                ticket,
                outcome,
            } => Ok(self.mux_receipt(handle, &ticket)?.finish(outcome).await),
        }
    }

    async fn begin_mux_input(
        &self,
        handle: RequestId,
        intent: mux_input::Intent,
        expect_enter: bool,
    ) -> Result<MuxInputReply, Refusal> {
        let scope = self
            .state()
            .clients
            .get(&handle)
            .filter(|entry| entry.ended.borrow().is_none())
            .map(|entry| entry.scope.clone())
            .ok_or(Refusal::REPLACED)?;
        let active = mux_input::Active::prepare(scope, intent, expect_enter).await;
        Ok(self.publish_mux_receipt(handle, active).await)
    }

    async fn publish_mux_receipt(
        &self,
        handle: RequestId,
        active: Result<Arc<mux_input::Active>, MuxInputReply>,
    ) -> MuxInputReply {
        let active = match active {
            Ok(active) => active,
            Err(outcome) => return outcome,
        };
        if self.install_mux_receipt(handle, active.clone()) {
            return MuxInputReply::Opened {
                ticket: active.ticket().to_owned(),
            };
        }
        let cleared = active.finish(MuxInputEnd::Refused).await;
        match cleared {
            MuxInputReply::Finished {
                outcome: MuxInputEnd::Refused,
            } => MuxInputReply::Refused,
            _ => MuxInputReply::Held,
        }
    }

    fn install_mux_receipt(&self, handle: RequestId, active: Arc<mux_input::Active>) -> bool {
        let mut state = self.state();
        if let Some(entry) = state.clients.get_mut(&handle)
            && entry.ended.borrow().is_none()
            && entry.mux_input.as_ref().is_none_or(|old| old.closed())
        {
            entry.mux_input = Some(active);
            return true;
        }
        false
    }

    fn mux_receipt(
        &self,
        handle: RequestId,
        ticket: &str,
    ) -> Result<Arc<mux_input::Active>, Refusal> {
        self.state()
            .clients
            .get(&handle)
            .and_then(|entry| entry.mux_input.as_ref())
            .filter(|active| active.ticket() == ticket)
            .cloned()
            .ok_or(Refusal::REPLACED)
    }
}

impl State {
    fn claims(&mut self, scope: &Scope) -> Arc<Claims> {
        self.sizing.retain(|id, (born, _)| {
            scope.mux.with_attachment(id, |row, _, _| row.born) == Some(*born)
        });
        self.sizing
            .entry(scope.registration.session_id.clone())
            .or_insert_with(|| (scope.target.born, Arc::default()))
            .1
            .clone()
    }

    fn retire_closed(&mut self, registration: &Registration) {
        let reaped = &mut self.reaped;
        self.clients
            .retain(|handle, entry| match *entry.ended.borrow() {
                Some(Ended::Exited(_))
                    if entry.scope.registration.session_id == registration.session_id
                        || !entry.scope.current() =>
                {
                    Self::remember_end(reaped, *handle);
                    false
                }
                Some(Ended::Unconfirmed) => entry.scope.current(),
                _ => true,
            });
    }

    fn confirm_end(&mut self, handle: RequestId) {
        if self.clients.remove(&handle).is_some() {
            Self::remember_end(&mut self.reaped, handle);
        }
    }

    fn remember_end(reaped: &mut VecDeque<RequestId>, handle: RequestId) {
        if reaped.len() == MAX_ATTACHMENTS {
            reaped.pop_front();
        }
        reaped.push_back(handle);
    }
}

fn spawn(scope: &Scope, size: TerminalSize, truecolor: bool) -> Result<AttachedTerminal, Refusal> {
    scope
        .mux
        .with_attach_session(&scope.registration, |row, socket| {
            let target = Target::from_session(row, socket)
                .filter(|target| target == &scope.target)
                .ok_or(Refusal::REPLACED)?;
            AttachedTerminal::attach(
                &target.socket,
                &target.name,
                &target.directory,
                size,
                truecolor,
            )
            .map_err(|_| Refusal::UNAVAILABLE)
        })
        .unwrap_or(Err(Refusal::REPLACED))
}

impl Entry {
    fn start(
        scope: Scope,
        attached: AttachedTerminal,
        ready: watch::Sender<()>,
        client_identity: ClientIdentity,
        size: TerminalSize,
        sizing: Arc<Claims>,
        display: Arc<Projection>,
    ) -> Self {
        let (terminal, client) = attached.into_parts();
        let terminal = Arc::new(terminal);
        let (input, incoming) = input::Queue::new();
        let (outgoing, output) = mpsc::channel(OUTPUT_SLOTS);
        let (end, ended) = watch::channel(None);
        let (stop, stop_requested) = watch::channel(());
        let (claimed, claim) = watch::channel(false);
        let task = Task {
            scope: scope.clone(),
            terminal: terminal.clone(),
            incoming,
            outgoing,
            stop: stop_requested,
            claim,
            ready,
            display: display.clone(),
        };
        tokio::spawn(async move {
            let ready = task.ready.clone();
            let ended = task.run(client).await;
            end.send_replace(Some(ended));
            ready.send_replace(());
        });
        let window = window::Window::new(scope.clone(), display.clone(), ended.clone());
        Self {
            client: client_identity,
            scope,
            terminal,
            input,
            mux_input: None,
            output,
            display,
            geometry: Geometry::new(size, window),
            sizing,
            ended,
            stop,
            claimed,
        }
    }

    fn read(
        &mut self,
        request: AttachmentRead,
        view: Option<RequestId>,
    ) -> Result<AttachmentReply, Refusal> {
        if request == AttachmentRead::Next {
            return self.next();
        }
        if request == AttachmentRead::FenceInput {
            let mut epoch = self.scope.input_epoch();
            *epoch = epoch.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
            return Ok(AttachmentReply::Accepted);
        }
        let read_or_claim = matches!(
            request,
            AttachmentRead::Geometry
                | AttachmentRead::Claim
                | AttachmentRead::DisplayPolicy { .. }
                | AttachmentRead::ResetDisplay
                | AttachmentRead::DesktopConnection { .. }
                | AttachmentRead::ClearDesktop
        );
        if self.ended.borrow().is_some() || !self.scope.available(read_or_claim) {
            return Err(Refusal::REPLACED);
        }
        self.claimed.send_if_modified(claim);
        match request {
            AttachmentRead::Claim => Ok(AttachmentReply::Accepted),
            AttachmentRead::ConfirmClient => {
                self.terminal
                    .confirms_client(self.client.pid, &self.client.tty)
                    .map_err(|_| Refusal::REPLACED)?;
                if !self.scope.available(false) {
                    return Err(Refusal::REPLACED);
                }
                Ok(AttachmentReply::Accepted)
            }
            AttachmentRead::ResetDisplay => {
                self.display.reset();
                Ok(AttachmentReply::Accepted)
            }
            AttachmentRead::DisplayPolicy { policy } => {
                self.display.policy(policy);
                Ok(AttachmentReply::Accepted)
            }
            AttachmentRead::Write {
                offset,
                total,
                bytes,
                tracked,
                tag,
            } => {
                let permit = self
                    .scope
                    .with_current(false, |session| input::Permit {
                        registration: session.registration.clone(),
                        epoch: *self.scope.input_epoch(),
                    })
                    .ok_or(Refusal::REPLACED)?;
                self.input.part(permit, offset, total, bytes, tracked, tag)
            }
            AttachmentRead::Resize {
                cols,
                rows,
                viewport,
                force,
            } => {
                let size = TerminalSize::try_new(cols, rows).map_err(|_| Refusal::INVALID)?;
                let viewport = match viewport {
                    AttachmentViewport::Unspecified => Viewport::Unspecified,
                    AttachmentViewport::Desktop => Viewport::Desktop,
                    AttachmentViewport::Small => Viewport::Small,
                };
                self.geometry
                    .resize(&self.terminal, &self.sizing, size, viewport, force, view)
            }
            AttachmentRead::DesktopConnection { id, connected } => {
                self.sizing.connected(id.get(), connected);
                Ok(AttachmentReply::Accepted)
            }
            AttachmentRead::DesktopActivity => {
                self.geometry.desktop_activity(&self.terminal, &self.sizing)
            }
            AttachmentRead::ClearDesktop => {
                self.sizing.clear();
                Ok(AttachmentReply::Accepted)
            }
            AttachmentRead::Geometry => Ok(self.geometry.report()),
            AttachmentRead::Next
            | AttachmentRead::FenceInput
            | AttachmentRead::NotifyHook { .. } => {
                unreachable!("handled before the current-pane check")
            }
        }
    }

    fn notify_hook(
        &self,
        waits: &WaitLane,
        handle: RequestId,
        signal: HookSignal,
    ) -> Result<AttachmentReply, Refusal> {
        if self.ended.borrow().is_some() {
            return Err(Refusal::REPLACED);
        }
        // Hook delivery observes the same registration allowed by attached waits.
        self.scope
            .with_current(true, |session| {
                let id = session.registration.session_id.as_str();
                waits.notify_attached_hook(
                    &id.encode_utf16().collect::<Vec<_>>(),
                    signal,
                    handle.get(),
                );
                AttachmentReply::Accepted
            })
            .ok_or(Refusal::REPLACED)
    }

    fn next(&mut self) -> Result<AttachmentReply, Refusal> {
        let ended = *self.ended.borrow();
        if self.scope.current()
            && let Ok(output) = self.output.try_recv()
        {
            return Ok(AttachmentReply::Output(output));
        }
        match ended {
            None => Ok(AttachmentReply::Waiting),
            Some(Ended::Exited(code)) => Ok(AttachmentReply::Exited { code }),
            Some(Ended::Unconfirmed) => Err(Refusal::UNKNOWN),
        }
    }
}

fn claim(claimed: &mut bool) -> bool {
    !std::mem::replace(claimed, true)
}

struct Task {
    scope: Scope,
    terminal: Arc<TerminalIo>,
    incoming: mpsc::Receiver<input::Write>,
    outgoing: mpsc::Sender<AttachmentOutput>,
    stop: watch::Receiver<()>,
    claim: watch::Receiver<bool>,
    ready: watch::Sender<()>,
    display: Arc<Projection>,
}

impl Task {
    async fn run(mut self, mut client: AttachClient) -> Ended {
        let output = output(
            &self.terminal,
            &self.scope,
            &self.outgoing,
            &self.display,
            &self.ready,
        );
        tokio::pin!(output);
        let input = input::run(
            &self.terminal,
            &self.scope,
            &mut self.incoming,
            self.scope.receipts.as_ref(),
        );
        tokio::pin!(input);
        let mut scope = interval(SCOPE_INTERVAL);
        scope.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let unclaimed = claim_expired(&mut self.claim);
        tokio::pin!(unclaimed);
        loop {
            tokio::select! {
                status = client.wait() => {
                    let drained = timeout(Duration::from_secs(1), &mut output).await;
                    return match (status, drained) {
                        (Ok(status), Ok(Ok(()))) => Ended::Exited(status.code().unwrap_or(1)),
                        _ => Ended::Unconfirmed,
                    };
                }
                finished = &mut output => {
                    if finished.is_ok()
                        && let Ok(Ok(status)) = timeout(Duration::from_secs(1), client.wait()).await
                    {
                        return Ended::Exited(status.code().unwrap_or(1));
                    }
                    break;
                }
                _ = &mut input => break,
                _ = self.stop.changed() => break,
                _ = &mut unclaimed => break,
                _ = scope.tick() => {
                    if !self.scope.current() {
                        break;
                    }
                }
            }
        }
        match client.end().await {
            Ok(()) => Ended::Exited(1),
            Err(_) => Ended::Unconfirmed,
        }
    }
}

async fn claim_expired(claim: &mut watch::Receiver<bool>) {
    if matches!(
        timeout(OPEN_ACK_TIMEOUT, claim.wait_for(|claimed| *claimed)).await,
        Ok(Ok(_))
    ) {
        std::future::pending::<()>().await;
    }
}

async fn output(
    terminal: &TerminalIo,
    scope: &Scope,
    outgoing: &mpsc::Sender<AttachmentOutput>,
    display: &Projection,
    ready: &watch::Sender<()>,
) -> io::Result<()> {
    let mut bytes = [0; OUTPUT_PART];
    loop {
        let slot = outgoing.reserve().await.map_err(io::Error::other)?;
        let size = terminal.read(&mut bytes).await?;
        if !scope.current() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if let Some(chunk) = display.project(&bytes[..size], scope) {
            slot.send(chunk);
            ready.send_replace(());
        }
        if size == 0 {
            return Ok(());
        }
    }
}
