//! The owner of the mux registry: which terminal sessions exist, the pane behind each, the
//! exits tmux reported for them, and the `mux-sessions.json` that outlives this process.
//!
//! The console's manager held all of this. Here it has one owner and one writer. The console
//! keeps the shape of a row, because the rest of the console still reads rows, and it asks
//! for every change: a claim before a create or respawn, a registration when the pane exists,
//! a replacement row when a property changed. Each answer is given from memory. Reading tmux
//! is the only wait, it is bounded by the [`Host`], and it never happens under the registry
//! lock.
#[cfg(target_os = "linux")]
use super::sessions::Session;
use super::{
    effects::{Effecting, HeldTexts, Installed},
    metadata::{MetadataPublisher, Unreconciled, Unsaved},
    sessions::{Claimant, DOCKER_PANE, LOCAL_HOOKS, Record, Sessions},
    viewer::{Evidence as ViewerEvidence, Proofs},
};
use reverie_contracts::docker_viewer::Observation;
#[cfg(target_os = "linux")]
use reverie_contracts::terminal_lane_v1::MuxName;
use reverie_contracts::{
    js_json::{self, Value},
    terminal_api::ProviderHookBinding,
    terminal_lane_v1::{
        Document, Effect, Effected, Exit, Flushed, Interval, Metadata, Mux as Published, Newline,
        Outcome, PaneLiveness, Part, Read, Reconciled, Refusal, Registration, Repaired, Reply,
        SessionId, Text, Viewer,
    },
    tmux_panes,
};
use reverie_core::{
    terminal_pane::{PaneExits, can_observe_exit},
    terminal_reconcile::{self, TrackedSession},
};
use reverie_host::{docker_pane::InnerEnd, docker_viewer_evidence, tmux_input, tmux_observation};
use reverie_pane_activity::activity::signed_out_pane;
use reverie_store::mux_metadata::{SavedMuxSessions, SavedPaneBinding, queue::Status};
use std::{
    collections::VecDeque,
    future::Future,
    io,
    path::Path,
    pin::Pin,
    sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at},
};

mod create;
mod mouse_mode;
mod wait_panes;
use wait_panes::{WaitPane, WaitPaneReads};
mod end;
mod environment;
mod respawn;
#[cfg(test)]
mod tests;

/// The file name of the saved registry in the Office data directory.
pub const SAVED_FILE: &str = "mux-sessions.json";

/// One bounded read of the Office tmux socket. `None` when tmux did not answer.
pub type Reading<'a> = Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>>;

/// What the registry needs from the machine. The installed host reads the Office tmux
/// socket; a test gives the readings it wants reconciled.
pub trait Host: Send + Sync + 'static {
    /// Every pane of the socket as the reconciliation reads it.
    fn reconciliation(&self) -> Reading<'_>;
    /// Every pane of the socket with its exit state.
    fn panes(&self) -> Reading<'_>;
    /// Milliseconds since the epoch.
    fn now(&self) -> f64;
    /// The working directory a discovered session is recorded with: the console's own.
    fn working_directory(&self) -> String;
    /// Carry out one tmux effect whose held texts are in place, within the host's own
    /// deadline for a tmux command.
    fn tmux(&self, effect: Effect) -> Effecting<'_>;
    /// Observe local hook evidence for the already selected registered pane.
    fn local_hooks<'a>(
        &'a self,
        binding: &'a SavedPaneBinding,
        generation: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<ProviderHookBinding>> + Send + 'a>>;
    /// Issue the best-effort inner stop once, after publishing the removal.
    fn end_inner(&self, command: InnerEnd);
    /// End the selected native transport while the original claim stays current.
    fn end_selected<'a>(
        &'a self,
        name: &'a str,
        selection: tmux_observation::RegisteredEnd,
        current: &'a (dyn Fn() -> bool + Sync),
    ) -> Effecting<'a>;
    /// The name of the Office socket.
    fn socket_name(&self) -> &str;
    /// The tmux server's process id and socket path as `PID|PATH`.
    fn server(&self) -> Reading<'_>;
    /// Every client of the socket in `reverie_host::tmux_observation::CLIENT_FORMAT`.
    fn clients(&self) -> Reading<'_>;
    /// Detach the client on terminal `tty`. Sends no signal.
    fn detach<'a>(&'a self, tty: &'a str) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
    /// Where the Docker viewer proof reads processes and the socket. `None` refuses every
    /// proof: a build without the packaged executable manifest reads no process.
    fn evidence(&self) -> Option<&dyn ViewerEvidence>;
}

/// The installed Office's tmux socket and this process's clock and working directory.
pub struct OfficeMux {
    socket: String,
    installed: Installed,
    evidence: Option<PackagedEvidence>,
}

impl OfficeMux {
    pub fn installed() -> Self {
        Self::named(tmux_observation::office_socket_name())
    }

    pub fn named(socket: String) -> Self {
        Self {
            socket,
            installed: Installed::default(),
            evidence: docker_viewer_evidence::ViewerEvidence::packaged().map(PackagedEvidence),
        }
    }
}

/// The packaged evidence reader of the Docker viewer proof.
struct PackagedEvidence(docker_viewer_evidence::ViewerEvidence);

impl ViewerEvidence for PackagedEvidence {
    fn process(&self, pid: u32) -> Option<Observation> {
        self.0.process(pid)
    }

    fn socket(&self, path: &str, name: &str) -> Option<(String, u32)> {
        let socket = self.0.socket(path, name)?;
        Some((socket.stamp, socket.peer))
    }
}

impl Host for OfficeMux {
    fn end_inner(&self, command: InnerEnd) {
        command.issue();
    }

    fn reconciliation(&self) -> Reading<'_> {
        Box::pin(tmux_observation::reconciliation_snapshot(&self.socket))
    }

    fn panes(&self) -> Reading<'_> {
        Box::pin(tmux_observation::snapshot(&self.socket))
    }

    fn now(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_millis() as f64)
    }

    /// The console is this process's child and was started in this directory.
    fn working_directory(&self) -> String {
        std::env::current_dir()
            .map(|directory| directory.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "/".into())
    }

    fn tmux(&self, effect: Effect) -> Effecting<'_> {
        Box::pin(self.installed.carry_out(&self.socket, effect))
    }

    fn local_hooks<'a>(
        &'a self,
        binding: &'a SavedPaneBinding,
        generation: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<ProviderHookBinding>> + Send + 'a>> {
        Box::pin(async move {
            let witness = tmux_observation::observe_provider_hooks(
                &self.socket,
                &binding.mux_name,
                binding.pid,
            )
            .await?;
            witness
                .matches_generation(generation)
                .then(|| witness.binding().clone())
        })
    }

    fn end_selected<'a>(
        &'a self,
        name: &'a str,
        selection: tmux_observation::RegisteredEnd,
        current: &'a (dyn Fn() -> bool + Sync),
    ) -> Effecting<'a> {
        Box::pin(async move {
            let result =
                tmux_observation::end_registered_if(&self.socket, name, selection, current).await;
            Outcome::Ended(super::effects::ended(result))
        })
    }

    fn socket_name(&self) -> &str {
        &self.socket
    }

    fn server(&self) -> Reading<'_> {
        Box::pin(tmux_observation::server_socket(&self.socket))
    }

    fn clients(&self) -> Reading<'_> {
        Box::pin(tmux_observation::clients(&self.socket))
    }

    fn detach<'a>(&'a self, tty: &'a str) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(tmux_observation::detach_client(&self.socket, tty))
    }

    fn evidence(&self) -> Option<&dyn ViewerEvidence> {
        self.evidence
            .as_ref()
            .map(|evidence| evidence as &dyn ViewerEvidence)
    }
}

fn log(message: &str) {
    let _ = reverie_diagnostics::stderr(format!("[office-terminals] {message}\n").as_bytes());
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => *value != 0.0 && !value.is_nan(),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

/// A row the console sent, as a record in the console's property order.
fn record(row: &Document) -> Result<Record, Refusal> {
    match js_json::parse(row.get(), 64) {
        Ok(Value::Object(object)) => Ok(Record::from_object(object)),
        _ => Err(Refusal::INVALID),
    }
}

fn new_record(row: &Document) -> Result<Record, Refusal> {
    let mut record = record(row)?;
    record.delete(LOCAL_HOOKS);
    Ok(record)
}

fn document(value: &Value) -> Option<Document> {
    let mut text = String::new();
    js_json::stringify(value, &mut text);
    Document::parse(text)
}

/// Whether tmux can attest to this session's exit: a local pane of known provenance.
fn observable(record: &Record) -> bool {
    can_observe_exit(
        true,
        record.get("discovered") == Some(&Value::Bool(true)),
        truthy(record.get("remote")),
        truthy(record.get("docker")),
    )
}

struct Registry {
    sessions: Sessions,
    exits: PaneExits,
    /// The registrations the owner ended most recently, newest last (`Published::ended`).
    ended: VecDeque<Registration>,
}

/// How many ended registrations the published state keeps.
const MAX_ENDED: usize = 64;

pub(super) static ACTIVITY_CAPTURES: LazyLock<tmux_observation::PaneCaptures> =
    LazyLock::new(tmux_observation::PaneCaptures::default);

/// What a reconciliation compares a session against after tmux has answered.
struct Saved {
    registration: Registration,
    mux_name: Option<Value>,
    pid: Option<Value>,
}

struct Inner {
    host: Box<dyn Host>,
    registry: Mutex<Registry>,
    publisher: MetadataPublisher,
    /// Called after every change the published state shows.
    changed: Arc<dyn Fn() + Send + Sync>,
    /// Counts finished pane exit reads, for the event feed.
    reads: watch::Sender<u64>,
    /// Counts the sessions the owner ended on its own account, for the event feed.
    ends: watch::Sender<u64>,
    watcher: Mutex<Option<JoinHandle<()>>>,
    mouse_watcher: Mutex<Option<(Interval, JoinHandle<()>)>>,
    wait_pane_reads: Mutex<WaitPaneReads>,
    /// Long texts between their parts.
    held: HeldTexts,
    /// The Docker viewer proof of each row that has one.
    proofs: Proofs,
    /// Where an effect the console waits for runs: a runtime of its own, so a synchronous
    /// read never waits on the Office runtime.
    blocking: OnceLock<Option<tokio::runtime::Runtime>>,
    /// Runs placeholder disposal after a synchronous claim release.
    runtime: tokio::runtime::Handle,
}

/// The mux registry and its saved file. Clones share one owner.
#[derive(Clone)]
pub struct Mux(Arc<Inner>);

impl Mux {
    /// The registry as `file` saved it. A file that cannot be read starts an empty registry
    /// and is reported, as the console's manager did. Must be called inside a Tokio runtime.
    pub fn restore(
        file: &Path,
        host: impl Host,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let changed: Arc<dyn Fn() + Send + Sync> = Arc::new(changed);
        let publisher = MetadataPublisher::publishing(file, Arc::clone(&changed))?;
        let root = file
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "metadata path"))?;
        let (sessions, dropped) = match file.exists().then(|| SavedMuxSessions::read(root)) {
            None => (Sessions::default(), 0),
            Some(Ok(saved)) => {
                let dropped = saved.duplicate_count();
                (Sessions::restore(saved.into_rows()), dropped)
            }
            Some(Err(error)) => {
                log(&format!("Failed to load sessions: {error}"));
                (Sessions::default(), 0)
            }
        };
        let mux = Self(Arc::new(Inner {
            host: Box::new(host),
            registry: Mutex::new(Registry {
                sessions,
                exits: PaneExits::default(),
                ended: VecDeque::new(),
            }),
            publisher,
            changed,
            reads: watch::Sender::new(0),
            ends: watch::Sender::new(0),
            watcher: Mutex::new(None),
            mouse_watcher: Mutex::new(None),
            wait_pane_reads: Mutex::default(),
            held: HeldTexts::default(),
            proofs: Proofs::default(),
            blocking: OnceLock::new(),
            runtime: tokio::runtime::Handle::current(),
        }));
        if dropped > 0 {
            log(&format!(
                "Dropped {dropped} duplicate mux session record(s) on load"
            ));
            mux.save(&mux.registry());
        }
        Ok(mux)
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.0
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Queue the registry as it is now for the saved file. Never waits.
    fn save(&self, registry: &Registry) {
        self.0.publisher.request(Some(registry.sessions.document()));
    }

    fn changed(&self) {
        (self.0.changed)();
    }

    /// Each status notice of the saved file's publication.
    pub fn notices(&self) -> watch::Receiver<(Option<Status>, bool)> {
        self.0.publisher.notices()
    }

    /// Counts the pane exit reads that have finished.
    pub fn exit_reads(&self) -> watch::Receiver<u64> {
        self.0.reads.subscribe()
    }

    /// Counts the sessions [`Mux::end`] ended.
    pub fn ends(&self) -> watch::Receiver<u64> {
        self.0.ends.subscribe()
    }

    /// The registered rows as they are now, in registry order. Kept rows are not sessions.
    pub fn rows(&self) -> Vec<js_json::Object> {
        self.registry()
            .sessions
            .iter()
            .map(|session| session.record.to_object())
            .collect()
    }

    /// Bind a saved pane observation to the original, current Office registration.
    pub fn registration_for_binding(
        &self,
        id: &str,
        binding: &SavedPaneBinding,
    ) -> Option<Registration> {
        let id = SessionId::parse(id)?;
        let registry = self.registry();
        let session = registry.sessions.get(&id)?;
        let current = SavedPaneBinding::from_fields(|key| session.record.get(key))?;
        (!registry.sessions.mutating(&id) && current == *binding)
            .then(|| session.registration.clone())
    }

    /// What the console reads without asking.
    pub fn published(&self) -> Option<Published> {
        let registry = self.registry();
        let sessions = registry
            .sessions
            .iter()
            .map(|session| {
                Some(reverie_contracts::terminal_lane_v1::Published {
                    registration: session.registration.clone(),
                    born: session.born,
                    row: document(&Value::Object(session.record.to_object()))?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let exits = registry
            .sessions
            .iter()
            .filter_map(|session| session.record.text("muxName"))
            .filter_map(|name| {
                let seen = registry.exits.get(&name)?;
                Some(Exit {
                    mux_name: name,
                    status: seen.exit.status,
                    signal: seen.exit.signal,
                    at: seen.exit.at,
                    reads: seen.reads,
                })
            })
            .collect();
        let status = serde_json::to_string(&self.0.publisher.status()).ok()?;
        Some(Published {
            sessions,
            mutations: registry.sessions.owned(),
            exits,
            ended: registry.ended.iter().cloned().collect(),
            metadata: Metadata {
                resource_id: self.0.publisher.resource_id().to_owned(),
                status: Document::parse(status)?,
            },
        })
    }

    /// Answer one synchronous registry request from memory. `None` when `read` is not a
    /// registry request.
    pub fn read(&self, read: Read) -> Option<Result<Reply, Refusal>> {
        self.read_for(Claimant::Console, read)
    }

    fn read_for(&self, claimant: Claimant, read: Read) -> Option<Result<Reply, Refusal>> {
        let ends_session = matches!(read, Read::MuxEndPublish { .. });
        let mut inner = None;
        let mut registry = self.registry();
        let (answer, saved) = match read {
            Read::SessionGraph { .. }
            | Read::SessionPane { .. }
            | Read::SessionDialogs { .. }
            | Read::SessionActivity { .. }
            | Read::RunSummaries { .. }
            | Read::Status
            | Read::Tmux { .. }
            | Read::Recording { .. }
            | Read::Wait { .. }
            | Read::ReserveInputWait { .. }
            | Read::ReserveReadWait { .. }
            | Read::Attachment { .. }
            | Read::AttachmentsReady
            | Read::RegisterConnection { .. }
            | Read::ReleaseConnection { .. }
            | Read::CountConnections { .. } => {
                return None;
            }
            Read::MuxBegin { session_id } => (begin(&mut registry, session_id, claimant), false),
            Read::MuxCreatePublish { mutation } => {
                (create::publish(&mut registry, &mutation), true)
            }
            Read::MuxEndPublish { mutation } => (
                end::publish(&mut registry, &mutation, claimant).map(|effect| {
                    inner = effect;
                    Reply::MuxDone
                }),
                true,
            ),
            Read::MuxRelease { mutation } => {
                self.discard_placeholder(registry.sessions.release(&mutation, claimant));
                (Ok(Reply::MuxDone), false)
            }
            Read::MuxRegister { row } => (register(&mut registry, &row), true),
            Read::MuxPut { registration, row } => (put(&mut registry, &registration, &row), true),
            Read::MuxRemove { registration } => (
                registry
                    .sessions
                    .remove(&registration)
                    .map(|_| Reply::MuxDone),
                true,
            ),
            Read::MuxAbandon { session_id } => (
                registry.sessions.abandon(&session_id).map(|pane| {
                    self.discard_placeholder(pane);
                    Reply::MuxDone
                }),
                false,
            ),
            Read::PaneExitClear { mux_name } => {
                registry.exits.clear(&mux_name);
                (Ok(Reply::MuxDone), false)
            }
        };
        if answer.is_ok() && saved {
            self.save(&registry);
        }
        drop(registry);
        if answer.is_ok() {
            if let Some(command) = inner {
                self.0.host.end_inner(command);
            }
            self.changed();
            if ends_session {
                self.0.ends.send_modify(|ends| *ends = ends.wrapping_add(1));
            }
        }
        Some(answer)
    }

    /// Compare the registry with tmux. See [`reverie_contracts::terminal_lane_v1::Operation`].
    pub async fn reconcile(&self) -> Result<Reconciled, Refusal> {
        let (ticket, saved) = {
            let mut registry = self.registry();
            if registry.sessions.has_mutations() {
                return Err(Refusal::RECONCILING);
            }
            let ticket = registry.exits.begin_read().ok_or(Refusal::RECONCILING)?;
            (ticket, saved(&registry.sessions))
        };
        let _slot = ExitRead { mux: self, ticket };
        let report = self.0.host.reconciliation().await;
        let now = self.0.host.now();
        let mut registry = self.registry();
        let rows = report
            .filter(|_| unchanged(&registry.sessions, &saved))
            .as_deref()
            .and_then(tmux_panes::reconciliation_rows);
        let Some(rows) = rows else {
            registry.exits.finish_read(ticket, &[], now);
            return Err(Refusal::UNVERIFIED);
        };
        if !registry.exits.finish_read(ticket, &rows, now) {
            return Err(Refusal::UNVERIFIED);
        }
        // A row whose name is not text is looked up under no name, as the manager did.
        let names: Vec<(&str, String)> = saved
            .iter()
            .map(|saved| {
                let name = match &saved.mux_name {
                    Some(Value::String(units)) => String::from_utf16_lossy(units),
                    _ => String::new(),
                };
                (saved.registration.session_id.as_str(), name)
            })
            .collect();
        let tracked: Vec<_> = names
            .iter()
            .map(|(id, mux_name)| TrackedSession { id, mux_name })
            .collect();
        let plan = terminal_reconcile::reconcile(&tracked, &rows);
        let mut result = Reconciled::default();
        for seen in &plan.tracked {
            track(&mut registry, seen.id, seen.pid, &mut result);
        }
        for name in &plan.unsafe_names {
            log(&format!(
                "Skipping discovered tmux session with unsafe name: {name}"
            ));
        }
        for found in &plan.discovered {
            let id = self.discover(&mut registry, &found.id, found.mux_name, found.pid, now);
            result.discovered.extend(id);
        }
        if !result.dead.is_empty() || !result.discovered.is_empty() {
            self.save(&registry);
        }
        drop(registry);
        self.changed();
        Ok(result)
    }

    /// Register an Office tmux session no row names. Its row is the one the manager wrote.
    fn discover(
        &self,
        registry: &mut Registry,
        id: &str,
        mux_name: &str,
        pid: i32,
        now: f64,
    ) -> Option<SessionId> {
        let id = SessionId::parse(id)?;
        if registry.sessions.get(&id).is_some() {
            return None;
        }
        let mut record = Record::default();
        record
            .set("sessionId", Some(text(id.as_str())))
            .set("muxName", Some(text(mux_name)))
            .set("pid", Some(Value::Number(f64::from(pid))))
            .set("createdAt", Some(Value::Number(now)))
            .set("workingDir", Some(text(&self.0.host.working_directory())))
            .set("mode", Some(text("claude")))
            .set("attached", Some(Value::Bool(false)))
            .set("name", Some(text(&format!("Restored: {mux_name}"))))
            .set("discovered", Some(Value::Bool(true)));
        registry.sessions.register(record)?;
        log(&format!(
            "Discovered unknown tmux session: {mux_name} (PID {pid})"
        ));
        Some(id)
    }

    /// One pane exit read. Skipped when no session can attest to an exit or a read is
    /// already running.
    pub async fn refresh_exits(&self) {
        let ticket = {
            let mut registry = self.registry();
            if !registry
                .sessions
                .iter()
                .any(|session| observable(&session.record))
            {
                return;
            }
            let Some(ticket) = registry.exits.begin_read() else {
                return;
            };
            ticket
        };
        let _slot = ExitRead { mux: self, ticket };
        let output = self.0.host.panes().await.unwrap_or_default();
        let rows = tmux_panes::parse(output.trim());
        self.registry()
            .exits
            .finish_read(ticket, &rows, self.0.host.now());
        self.changed();
    }

    /// Read pane exits at `interval` and announce each read, or stop when `None`. A second
    /// watch replaces the first.
    pub fn watch_exits(&self, interval: Option<Interval>) {
        let watcher = interval.map(|interval| {
            let mux = Arc::downgrade(&self.0);
            tokio::spawn(watch(mux, interval))
        });
        let previous = std::mem::replace(
            &mut *self
                .0
                .watcher
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            watcher,
        );
        if let Some(previous) = previous {
            previous.abort();
        }
    }

    /// Carry out one tmux effect, or hold or hand out a part of a long text.
    pub async fn tmux(&self, effect: Effect) -> Result<Outcome, Refusal> {
        let held = &self.0.held;
        match effect {
            Effect::CreateClaimed {
                mutation,
                history_limit,
                environment,
            } => {
                self.create_placeholder(&mutation, history_limit, environment)
                    .await
            }
            Effect::LaunchCreated(_)
            | Effect::SetEnvironment {
                mutation: Some(_), ..
            } => self.complete_launch_setup(held.resolve(effect)?).await,
            Effect::EndClaimed { mutation, scope } => self.end_claimed(&mutation, scope).await,
            Effect::Respawn(_) => {
                let Effect::Respawn(request) = held.resolve(effect)? else {
                    return Err(Refusal::INVALID);
                };
                self.respawn(request).await
            }
            Effect::Hold { part, to } => held.hold(part, to),
            Effect::Take { held: rest } => held.take(rest),
            Effect::RegisteredLiveness { name, registration } => {
                self.registered_liveness(&registration, &name).await
            }
            Effect::WaitPaneDead { name, registration } => {
                self.wait_pane_dead(registration, name).await
            }
            Effect::ProviderObservation {
                name,
                registration,
                capture_screen,
            } => {
                let observation = self
                    .provider_observation(&registration, &name, capture_screen)
                    .await?;
                Ok(held.answer(observation))
            }
            Effect::ObserveLocalHooks {
                registration,
                generation,
            } => self.observe_local_hooks(&registration, &generation).await,
            Effect::PublishLocalHooks {
                registration,
                ticket,
            } => self
                .update_local_hooks(|sessions| sessions.publish_local_hooks(&registration, ticket)),
            Effect::ClearLocalHooks { registration } => {
                self.update_local_hooks(|sessions| sessions.clear_local_hooks(&registration))
            }
            Effect::SignIn { name, registration } => self.sign_in(&registration, &name).await,
            Effect::ActivityScreen {
                name,
                registration,
                escapes,
            } => {
                let screen = self.activity_screen(&registration, &name, escapes).await?;
                Ok(held.answer(Outcome::Text(screen.map(|part| Part { part, rest: None }))))
            }
            Effect::Newline {
                name,
                registration,
                chord,
            } => Ok(self.newline(&registration, &name, chord).await),
            Effect::Viewer(viewer) => match held.resolve(Effect::Viewer(viewer))? {
                Effect::Viewer(viewer) => Ok(Outcome::Done(self.viewer(viewer).await)),
                _ => Err(Refusal::INVALID),
            },
            Effect::Replay {
                registration: Some(registration),
                name,
                pane,
                history,
            } => {
                let original = self.replay_binding(&registration, &name)?;
                let effect = held.resolve(Effect::Replay {
                    registration: None,
                    name: name.clone(),
                    pane,
                    history,
                })?;
                let outcome = self.0.host.tmux(effect).await;
                if self.replay_binding(&registration, &name)? != original {
                    return Err(Refusal::REPLACED);
                }
                Ok(held.answer(outcome))
            }
            effect => {
                let effect = held.resolve(effect)?;
                Ok(held.answer(self.0.host.tmux(effect).await))
            }
        }
    }

    async fn registered_liveness(
        &self,
        registration: &Registration,
        name: &str,
    ) -> Result<Outcome, Refusal> {
        let pid = self.registered_pid(registration, name)?;
        let result = self.pane_liveness(name, pid).await;
        self.verify_registered_pid(registration, name, pid)?;
        Ok(Outcome::RegisteredLiveness(result))
    }

    async fn wait_pane_dead(
        &self,
        registration: Registration,
        name: String,
    ) -> Result<Outcome, Refusal> {
        let pid = self.registered_pid(&registration, &name)?;
        let pane = WaitPane {
            registration,
            name,
            pid,
        };
        let started = Instant::now();
        let cached = self.wait_pane_reads().recent(&pane, started);
        if let Some(dead) = cached {
            self.verify_registered_pid(&pane.registration, &pane.name, pane.pid)?;
            return Ok(Outcome::Done(dead));
        }
        let dead = self.pane_liveness(&pane.name, pane.pid).await == PaneLiveness::Dead;
        self.verify_registered_pid(&pane.registration, &pane.name, pane.pid)?;
        self.wait_pane_reads().remember(pane, started, dead);
        Ok(Outcome::Done(dead))
    }

    fn wait_pane_reads(&self) -> MutexGuard<'_, WaitPaneReads> {
        self.0
            .wait_pane_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn verify_registered_pid(
        &self,
        registration: &Registration,
        name: &str,
        pid: i32,
    ) -> Result<(), Refusal> {
        if self.registered_pid(registration, name)? != pid {
            return Err(Refusal::REPLACED);
        }
        Ok(())
    }

    async fn pane_liveness(&self, name: &str, pid: i32) -> PaneLiveness {
        let report = self.0.host.tmux(Effect::Liveness).await;
        let text = match &report {
            Outcome::Text(Some(part)) if part.rest.is_none() => Some(part.part.as_str()),
            _ => None,
        };
        tmux_panes::registered_liveness(text, name, pid).into()
    }

    async fn provider_observation(
        &self,
        registration: &Registration,
        name: &str,
        capture_screen: bool,
    ) -> Result<Outcome, Refusal> {
        let pid = self.registered_pid(registration, name)?;
        let before = self.pane_liveness(name, pid).await;
        self.verify_registered_pid(registration, name, pid)?;
        let (after, text) = if matches!(before, PaneLiveness::Live { .. }) {
            let text = if capture_screen {
                self.capture_live_screen(name, pid, false)
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            let after = self.pane_liveness(name, pid).await;
            self.verify_registered_pid(registration, name, pid)?;
            (after, text.filter(|_| before == after))
        } else {
            (before, None)
        };
        Ok(Outcome::ProviderObservation {
            before,
            after,
            screen: text.map(|part| Part { part, rest: None }),
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn input_keys(
        &self,
        name: &MuxName,
        pid: i32,
        keys: reverie_contracts::terminal_lane_v1::Keys,
    ) -> Result<reverie_host::tmux_input::Input, Refusal> {
        let effect = self.0.held.resolve(Effect::Input {
            name: name.as_str().to_owned(),
            pid,
            keys,
        })?;
        let Effect::Input { keys, .. } = effect else {
            return Err(Refusal::INVALID);
        };
        super::effects::input(keys).ok_or(Refusal::INVALID)
    }

    async fn sign_in(&self, registration: &Registration, name: &str) -> Result<Outcome, Refusal> {
        Ok(Outcome::SignedOut(
            self.activity_screen(registration, name, true)
                .await?
                .map(|text| signed_out_pane(Some(&text))),
        ))
    }

    async fn activity_screen(
        &self,
        registration: &Registration,
        name: &str,
        escapes: bool,
    ) -> Result<Option<String>, Refusal> {
        let binding = self.replay_binding(registration, name)?;
        if binding.remote {
            return Err(Refusal::REPLACED);
        }
        let screen = self.capture_live_screen(name, binding.pid, escapes).await?;
        if self.replay_binding(registration, name)? != binding {
            return Err(Refusal::REPLACED);
        }
        Ok(screen)
    }

    async fn capture_live_screen(
        &self,
        name: &str,
        pid: i32,
        escapes: bool,
    ) -> Result<Option<String>, Refusal> {
        let socket = self.0.host.socket_name();
        let Some(pane) = tmux_observation::registered_live_pane(socket, name, pid).await else {
            return Err(Refusal::REPLACED);
        };
        let frame = ACTIVITY_CAPTURES
            .registered_screen(socket, &pane, escapes)
            .await;
        if !pane.processes_current().await {
            return Err(Refusal::REPLACED);
        }
        Ok(frame.map(|frame| frame.text))
    }

    async fn newline(&self, registration: &Registration, name: &str, chord: Newline) -> Outcome {
        let Ok(binding) = self.replay_binding(registration, name) else {
            return Outcome::Effected(Effected::Refused);
        };
        if binding.remote {
            return Outcome::Effected(Effected::Refused);
        }
        let socket = self.0.host.socket_name();
        let Some(pane) = tmux_observation::registered_live_pane(socket, name, binding.pid).await
        else {
            return Outcome::Effected(Effected::Refused);
        };
        if !pane.processes_current().await || self.replay_binding(registration, name) != Ok(binding)
        {
            return Outcome::Effected(Effected::Refused);
        }
        let Some(issued) =
            tmux_input::start_registered(socket, &pane, tmux_input::Input::Newline(chord))
        else {
            return Outcome::Effected(Effected::Refused);
        };
        Outcome::Effected(super::effects::outcome(issued.outcome().await))
    }

    async fn observe_local_hooks(
        &self,
        registration: &Registration,
        generation: &str,
    ) -> Result<Outcome, Refusal> {
        let (ticket, binding) = self
            .registry()
            .sessions
            .begin_local_hook_observation(registration)?;
        let evidence = self.0.host.local_hooks(&binding, generation).await;
        let observation = self.registry().sessions.finish_local_hook_observation(
            registration,
            ticket,
            evidence,
        )?;
        Ok(Outcome::LocalHookObservation(observation))
    }

    fn update_local_hooks(
        &self,
        update: impl FnOnce(&mut Sessions) -> Result<bool, Refusal>,
    ) -> Result<Outcome, Refusal> {
        let mut registry = self.registry();
        if update(&mut registry.sessions)? {
            self.save(&registry);
            drop(registry);
            self.changed();
        }
        Ok(Outcome::Done(true))
    }

    fn replay_binding(
        &self,
        original: &Registration,
        name: &str,
    ) -> Result<SavedPaneBinding, Refusal> {
        self.read_registration(original, |record| {
            SavedPaneBinding::from_fields(|field| record.get(field))
                .filter(|binding| binding.mux_name == name)
        })
    }

    fn registered_pid(&self, original: &Registration, name: &str) -> Result<i32, Refusal> {
        reverie_core::terminal_reconcile::local_name_fragment(name).ok_or(Refusal::INVALID)?;
        self.read_registration(original, |record| {
            if record.text("muxName").as_deref() != Some(name) {
                return None;
            }
            let Value::Number(pid) = record.get("pid")? else {
                return None;
            };
            ((1. ..=f64::from(i32::MAX)).contains(pid) && pid.fract() == 0.).then_some(*pid as i32)
        })
    }

    fn read_registration<T>(
        &self,
        original: &Registration,
        read: impl FnOnce(&Record) -> Option<T>,
    ) -> Result<T, Refusal> {
        let registry = self.registry();
        let id = &original.session_id;
        let current = registry.sessions.get(id).ok_or(Refusal::REPLACED)?;
        if registry.sessions.mutating(id) || current.registration != *original {
            return Err(Refusal::REPLACED);
        }
        read(&current.record).ok_or(Refusal::REPLACED)
    }

    /// One question to a Docker viewer proof, or a change to the console's client of it.
    async fn viewer(&self, viewer: Viewer) -> bool {
        match viewer {
            Viewer::Capture {
                registration,
                command,
            } => match command {
                Text::Inline(command) => self.capture(&registration, &command).await,
                Text::Held { .. } => false,
            },
            Viewer::Issued { registration } => self.issued(&registration),
            Viewer::Server { registration } => self.original_server(&registration),
            Viewer::Attachable { registration } => self.attachable(&registration),
            Viewer::Client {
                registration,
                pid,
                tty,
            } => self.client(&registration, pid, &tty).await,
            Viewer::Detach {
                registration,
                pid,
                tty,
            } => self.detach(&registration, pid, &tty).await,
            Viewer::Gone {
                registration,
                pid,
                tty,
            } => self.gone(&registration, pid, &tty).await,
        }
    }

    pub(super) fn host(&self) -> &dyn Host {
        &*self.0.host
    }

    pub(super) fn proofs(&self) -> &Proofs {
        &self.0.proofs
    }

    /// `read` of the row of `registration`, while it is the session's registration.
    pub(super) fn with_session<T>(
        &self,
        registration: &Registration,
        read: impl FnOnce(&js_json::Object) -> T,
    ) -> Option<T> {
        let registry = self.registry();
        let session = registry.sessions.get(&registration.session_id)?;
        (session.registration == *registration).then(|| read(&session.record.to_object()))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn with_attach_session<T>(
        &self,
        registration: &Registration,
        read: impl FnOnce(&Session, &str) -> T,
    ) -> Option<T> {
        let registry = self.registry();
        let session = registry.sessions.get(&registration.session_id)?;
        (session.registration == *registration
            && !registry.sessions.mutating(&registration.session_id))
        .then(|| read(session, self.0.host.socket_name()))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn with_attachment<T>(
        &self,
        session_id: &SessionId,
        read: impl FnOnce(&Session, &str, bool) -> T,
    ) -> Option<T> {
        let registry = self.registry();
        let session = registry.sessions.get(session_id)?;
        Some(read(
            session,
            self.0.host.socket_name(),
            registry.sessions.mutating(session_id),
        ))
    }

    /// [`Mux::tmux`] for a caller that blocks until the answer. The effect runs on a runtime
    /// of the owner's own, so it neither waits on the Office runtime nor needs one.
    pub fn tmux_blocking(&self, effect: Effect) -> Result<Outcome, Refusal> {
        let runtime = self
            .0
            .blocking
            .get_or_init(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok()
            })
            .as_ref()
            .ok_or(Refusal::UNAVAILABLE)?;
        let run = || runtime.block_on(self.tmux(effect));
        if tokio::runtime::Handle::try_current().is_err() {
            return run();
        }
        // A runtime cannot block inside another: a caller on one waits on a thread of its own.
        std::thread::scope(|scope| scope.spawn(run).join()).unwrap_or(Err(Refusal::UNAVAILABLE))
    }

    /// Wait for the saved file to hold the registry as it is now.
    pub async fn flush(&self) -> Flushed {
        match self.0.publisher.flush().await {
            Ok(()) => Flushed::Saved,
            Err(Unsaved::Deferred(_)) => Flushed::Deferred,
            Err(Unsaved::Unconfirmed(_)) => Flushed::Unconfirmed,
        }
    }

    /// Repair a publication incident with the registry as it is now. The registry may not
    /// change while the repair is written; the console checks its own authority before it
    /// asks and after it is answered.
    pub async fn repair(&self, writer: &str, incident: &str) -> Repaired {
        let read = {
            let mux = self.clone();
            move || mux.registry().sessions.document()
        };
        let repaired = self.0.publisher.reconcile(writer, incident, read, || true);
        let outcome = match repaired.await {
            Ok(receipt) => serde_json::to_string(&receipt)
                .ok()
                .and_then(Document::parse)
                .map_or(Repaired::Unconfirmed, |receipt| Repaired::Reconciled {
                    receipt,
                }),
            Err(Unreconciled::Changed) => Repaired::Changed,
            Err(Unreconciled::Busy) => Repaired::Busy,
            Err(Unreconciled::Unconfirmed(_)) => Repaired::Unconfirmed,
        };
        self.changed();
        outcome
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let watcher = self
            .watcher
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(watcher) = watcher.take() {
            watcher.abort();
        }
        // The Office runtime may be what drops the owner, and a runtime may not be dropped there.
        if let Some(Some(blocking)) = self.blocking.take() {
            blocking.shutdown_background();
        }
    }
}

/// A pane exit read in flight. A read dropped before it finished, as a cancelled request or an
/// aborted watcher drops it, gives its slot back: otherwise every later reconciliation would
/// be refused and exits never read again until the front restarts. A read that finished has
/// already given it back, and this changes nothing.
struct ExitRead<'a> {
    mux: &'a Mux,
    ticket: u32,
}

impl Drop for ExitRead<'_> {
    fn drop(&mut self) {
        self.mux.registry().exits.abandon_read(self.ticket);
    }
}

fn begin(
    registry: &mut Registry,
    session_id: SessionId,
    claimant: Claimant,
) -> Result<Reply, Refusal> {
    let mutation = registry
        .sessions
        .begin_for(session_id, claimant)
        .ok_or(Refusal::OWNED)?;
    // A pane is about to be replaced: a read that began before must not record its exit.
    registry.exits.invalidate_read();
    Ok(Reply::MuxBegun { mutation })
}

fn register(registry: &mut Registry, row: &Document) -> Result<Reply, Refusal> {
    let mut row = new_record(row)?;
    row.delete(DOCKER_PANE);
    let registration = registry.sessions.register(row).ok_or(Refusal::INVALID)?;
    Ok(Reply::MuxRegistered { registration })
}

fn put(
    registry: &mut Registry,
    registration: &Registration,
    row: &Document,
) -> Result<Reply, Refusal> {
    let replacement = record(row)?;
    registry.sessions.change(registration, |record| {
        record.replace_console_fields(replacement)
    })?;
    Ok(Reply::MuxDone)
}

fn saved(sessions: &Sessions) -> Vec<Saved> {
    sessions
        .iter()
        .map(|session| Saved {
            registration: session.registration.clone(),
            mux_name: session.record.get("muxName").cloned(),
            pid: session.record.get("pid").cloned(),
        })
        .collect()
}

/// Whether the registry is still the one a reconciliation read before it asked tmux.
fn unchanged(sessions: &Sessions, saved: &[Saved]) -> bool {
    !sessions.has_mutations()
        && sessions.iter().count() == saved.len()
        && saved.iter().all(|saved| {
            sessions
                .get(&saved.registration.session_id)
                .is_some_and(|session| {
                    session.registration == saved.registration
                        && session.record.get("muxName") == saved.mux_name.as_ref()
                        && session.record.get("pid") == saved.pid.as_ref()
                })
        })
}
/// Note what tmux said of one tracked session: its pane, or that it is gone.
fn track(registry: &mut Registry, id: &str, pid: Option<i32>, result: &mut Reconciled) {
    let Some(id) = SessionId::parse(id) else {
        return;
    };
    let Some(session) = registry.sessions.get(&id) else {
        return;
    };
    let registration = session.registration.clone();
    let Some(pid) = pid else {
        let name = session.record.text("muxName");
        if registry.sessions.remove(&registration).is_ok() {
            if let Some(name) = name {
                registry.exits.clear(&name);
            }
            result.dead.push(id);
        }
        return;
    };
    let pid = Value::Number(f64::from(pid));
    if session.record.get("pid") != Some(&pid) && !registry.sessions.mutating(&id) {
        // The same row with the pane tmux has now. Its registration stays.
        let _ = registry.sessions.change(&registration, |record| {
            record.set("pid", Some(pid));
        });
    }
    result.alive.push(id);
}

/// Read pane exits at `interval` for as long as the registry lives, and count each read.
async fn watch(mux: std::sync::Weak<Inner>, interval: Interval) {
    let period = interval.duration();
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        let Some(mux) = mux.upgrade().map(Mux) else {
            return;
        };
        mux.refresh_exits().await;
        mux.0
            .reads
            .send_modify(|reads| *reads = reads.wrapping_add(1));
    }
}
