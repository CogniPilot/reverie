//! The Docker viewer proof of each registered row, held by the owner of the registry.
//!
//! A website Docker pane is a tmux client that runs `docker exec` into an employee's
//! container. The proof ties streaming it, its snapshot and its input to the process the
//! console launched there and to nothing that took its place
//! (`reverie_contracts::docker_viewer::Pane`). The owner reads every piece of evidence itself:
//! the processes from `/proc`, the socket's file and the process that accepts on it, and the
//! clients tmux lists. The console names a registration and, for its own attach client, that
//! client's process and terminal; what it says is never evidence.
//!
//! A proof is bound to its [`Registration`] and to the row's placement as it was taken. The
//! console checks its own admission before it asks and again after it is answered: a lane
//! handler never waits on the console.
use super::mux::Mux;
use reverie_contracts::{
    docker_viewer::{ClientServer, Command, Issue, Observation, Pane, Witness},
    js_json::{self, Object, Value},
    terminal_lane_v1::{Registration, SessionId},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

/// What the proof reads of the machine. Each read is bounded and read-only.
pub trait Evidence: Send + Sync {
    /// Qualified facts of one process of this account in this PID namespace.
    fn process(&self, pid: u32) -> Option<Observation>;
    /// The stamp of the private Office socket at exactly `path`, named `name`, with the process
    /// that accepts on it now.
    fn socket(&self, path: &str, name: &str) -> Option<(String, u32)>;
}

/// The row fields a proof is bound to, as `placement` in the console's proof was.
const PLACEMENT: [&str; 9] = [
    "sessionId",
    "muxName",
    "owner",
    "pid",
    "docker",
    "remote",
    "mode",
    "workingDir",
    "createdAt",
];

/// How often a capture is tried when the shell is caught in its exec of Docker.
const CAPTURE_TRIES: usize = 3;
const CAPTURE_PAUSE: Duration = Duration::from_millis(10);
/// The most clients one census may list.
const MAX_CLIENTS: usize = 128;

/// What one proof is bound to.
struct Bound {
    registration: Registration,
    placement: Vec<Option<Value>>,
    mux_name: String,
    pane: u32,
    server: u32,
    socket_path: String,
}

struct Proof {
    bound: Bound,
    pane: Pane,
}

/// The proofs the owner holds, one per session id at most.
#[derive(Default)]
pub(super) struct Proofs(Mutex<HashMap<SessionId, Arc<Mutex<Proof>>>>);

impl Proofs {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Arc<Mutex<Proof>>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The proof of exactly `registration`. A proof of an earlier registration is dropped.
    fn get(&self, registration: &Registration) -> Option<Arc<Mutex<Proof>>> {
        let mut map = self.map();
        let proof = map.get(&registration.session_id)?.clone();
        if lock(&proof).bound.registration == *registration {
            return Some(proof);
        }
        map.remove(&registration.session_id);
        None
    }
}

fn lock(proof: &Mutex<Proof>) -> std::sync::MutexGuard<'_, Proof> {
    proof.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the console launched in the pane.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launched {
    argv: Vec<String>,
    shell: String,
    legacy: Option<Vec<String>>,
}

/// The reads a proof makes, bound to its row and server.
struct Reads<'a> {
    mux: &'a Mux,
    evidence: &'a dyn Evidence,
    bound: &'a Bound,
    socket: &'a str,
}

impl Witness for Reads<'_> {
    /// The console checks its own admission before it asks and after it is answered.
    fn admitted(&mut self) -> bool {
        true
    }

    fn scope(&mut self) -> bool {
        self.mux.placed(&self.bound.registration).as_ref() == Some(&self.bound.placement)
    }

    fn process(&mut self, pid: u32) -> Option<Observation> {
        self.evidence.process(pid)
    }

    fn socket(&mut self) -> Option<String> {
        let (stamp, peer) = self.evidence.socket(&self.bound.socket_path, self.socket)?;
        (peer == self.bound.server).then_some(stamp)
    }
}

/// The placement of a row, in [`PLACEMENT`] order.
pub(super) fn placement(row: &Object) -> Vec<Option<Value>> {
    PLACEMENT.iter().map(|key| row.get(key).cloned()).collect()
}

/// The row as `Command::confirm` reads it.
fn confirmed_row(row: &Object) -> String {
    let mut object = Object::default();
    for key in ["sessionId", "remote", "discovered", "docker"] {
        if let Some(value) = row.get(key) {
            object.set(key, value.clone());
        }
    }
    let mut text = String::new();
    js_json::stringify(&Value::Object(object), &mut text);
    text
}

/// `PID|PATH` as tmux reports its server, when both are sound.
fn server(report: &str) -> Option<(u32, String)> {
    let (pid, path) = report.split_once('|')?;
    let pid = number(pid)?;
    let normal = path.strip_prefix('/').is_some_and(|tail| {
        path.len() <= 4096
            && !path.contains(['\0', '\r', '\n', '|'])
            && tail.split('/').all(|part| !matches!(part, "" | "." | ".."))
    });
    normal.then(|| (pid, path.to_owned()))
}

/// A process id: a positive decimal without a leading zero, and not 1.
fn number(text: &str) -> Option<u32> {
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse()
        .ok()
        .filter(|pid| (2..=i32::MAX as u32).contains(pid))
}

/// One client as `list-clients` reported it.
#[derive(Debug, PartialEq)]
struct Client<'a> {
    pid: u32,
    tty: &'a str,
    name: &'a str,
    session: &'a str,
    server: u32,
    socket: &'a str,
    pane: u32,
    windows: u32,
    panes: u32,
}

/// Every client of one census, all of one server and socket. Any line that is not sound, or a
/// second server, makes the census unreadable.
fn census(text: &str) -> Option<Vec<Client<'_>>> {
    let text = text.trim_end_matches('\n');
    if text.is_empty() {
        return Some(Vec::new());
    }
    let clients = text
        .split('\n')
        .take(MAX_CLIENTS + 1)
        .map(|line| {
            let fields: Vec<&str> = line.split('|').collect();
            let [
                pid,
                tty,
                name,
                session,
                server,
                socket,
                pane,
                windows,
                panes,
            ] = fields[..]
            else {
                return None;
            };
            if name.is_empty() || session.is_empty() {
                return None;
            }
            Some(Client {
                pid: number(pid)?,
                tty,
                name,
                session,
                server: number(server)?,
                socket,
                pane: number(pane)?,
                windows: windows.parse().ok().filter(|count| *count > 0)?,
                panes: panes.parse().ok().filter(|count| *count > 0)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let first = clients.first()?;
    (clients.len() <= MAX_CLIENTS
        && clients
            .iter()
            .all(|client| client.server == first.server && client.socket == first.socket))
    .then_some(clients)
}

/// The one client of `tty` in `clients`, when it is the client `pid` and nothing else claims
/// that process or terminal.
fn only<'a>(clients: &'a [Client<'a>], pid: u32, tty: &str) -> Option<&'a Client<'a>> {
    let mut matches = clients
        .iter()
        .filter(|client| client.pid == pid || client.tty == tty || client.name == tty);
    let client = matches.next()?;
    (matches.next().is_none() && client.pid == pid && client.tty == tty && client.name == tty)
        .then_some(client)
}

impl Mux {
    /// The placement of `registration`'s row, while it is the session's registration.
    pub(super) fn placed(&self, registration: &Registration) -> Option<Vec<Option<Value>>> {
        self.with_session(registration, placement)
    }

    fn evidence(&self) -> Option<&dyn Evidence> {
        self.host().evidence()
    }

    /// The server the console's client and a proof are attached to, as tmux reports it now.
    async fn server_now(&self) -> Option<(u32, String)> {
        server(&self.host().server().await?)
    }

    /// Take the proof of the pane the console has just launched for `registration`.
    pub(super) async fn capture(&self, registration: &Registration, launched: &str) -> bool {
        let Ok(launched) = serde_json::from_str::<Launched>(launched) else {
            return false;
        };
        let Some((row, bound)) = self.with_session(registration, |row| {
            let pane = match row.get("pid") {
                Some(Value::Number(pid)) if pid.fract() == 0.0 => *pid as u32,
                _ => 0,
            };
            let mux_name = match row.get("muxName") {
                Some(Value::String(units)) => String::from_utf16_lossy(units),
                _ => String::new(),
            };
            (confirmed_row(row), (placement(row), mux_name, pane))
        }) else {
            return false;
        };
        let Some(command) = Command::confirm(
            launched.argv,
            launched.shell,
            &row,
            launched.legacy.as_deref(),
        ) else {
            return false;
        };
        let (Some((server, socket_path)), Some(evidence)) =
            (self.server_now().await, self.evidence())
        else {
            return false;
        };
        let (placement, mux_name, pane) = bound;
        let bound = Bound {
            registration: registration.clone(),
            placement,
            mux_name,
            pane,
            server,
            socket_path,
        };
        let socket = self.host().socket_name();
        for attempt in 0..CAPTURE_TRIES {
            if attempt > 0 {
                tokio::time::sleep(CAPTURE_PAUSE).await;
            }
            let issue = Issue {
                command: command.clone(),
                pane: bound.pane,
                server: bound.server,
                socket_path: &bound.socket_path,
                socket_name: socket,
                mux_name: &bound.mux_name,
            };
            let mut reads = Reads {
                mux: self,
                evidence,
                bound: &bound,
                socket,
            };
            if let Some(pane) = Pane::capture(issue, &mut reads) {
                let proof = Arc::new(Mutex::new(Proof { bound, pane }));
                self.proofs()
                    .map()
                    .insert(registration.session_id.clone(), proof);
                return true;
            }
        }
        false
    }

    /// Run `check` on the proof of `registration` with the owner's reads.
    fn check(
        &self,
        registration: &Registration,
        check: impl FnOnce(&mut Pane, &mut Reads<'_>) -> bool,
    ) -> bool {
        let (Some(proof), Some(evidence)) = (self.proofs().get(registration), self.evidence())
        else {
            return false;
        };
        let mut proof = lock(&proof);
        let Proof { bound, pane } = &mut *proof;
        let mut reads = Reads {
            mux: self,
            evidence,
            bound,
            socket: self.host().socket_name(),
        };
        check(pane, &mut reads)
    }

    pub(super) fn issued(&self, registration: &Registration) -> bool {
        self.check(registration, |pane, reads| pane.issued(reads))
    }

    pub(super) fn original_server(&self, registration: &Registration) -> bool {
        self.check(registration, |pane, reads| pane.server(reads))
    }

    pub(super) fn attachable(&self, registration: &Registration) -> bool {
        self.check(registration, |pane, reads| pane.attachable(reads))
    }

    /// Whether the console's client `pid` on `tty` shows the proven pane alone, attached to the
    /// proven server through the proven socket, in two censuses between currency checks.
    pub(super) async fn client(&self, registration: &Registration, pid: u32, tty: &str) -> bool {
        for _ in 0..2 {
            let Some(text) = self.host().clients().await else {
                return false;
            };
            // Read before the proof is locked: the census is held to the proof's own binding,
            // and the pairing reads the proof's currency on both sides of it.
            let scope = self.client_server(registration, &text, pid, tty);
            if !self.check(registration, |pane, reads| {
                pane.client_server(reads, || scope)
            }) {
                return false;
            }
        }
        true
    }

    /// The server and socket the client `pid` on `tty` is attached to, when the census shows it
    /// as the only client of that terminal, on the proven pane alone.
    fn client_server(
        &self,
        registration: &Registration,
        text: &str,
        pid: u32,
        tty: &str,
    ) -> Option<ClientServer> {
        let proof = self.proofs().get(registration)?;
        let (mux_name, pane, path) = {
            let proof = lock(&proof);
            let bound = &proof.bound;
            (
                bound.mux_name.clone(),
                bound.pane,
                bound.socket_path.clone(),
            )
        };
        let clients = census(text)?;
        let client = only(&clients, pid, tty)?;
        // A pane swapped, joined or opened beside the registered one would take this
        // client's output and keys.
        if client.session != mux_name
            || client.windows != 1
            || client.panes != 1
            || client.pane != pane
            || client.socket != path
        {
            return None;
        }
        let evidence = self.evidence()?;
        let birth = evidence.process(client.server)?.identity().birth.clone();
        let (stamp, peer) = evidence.socket(client.socket, self.host().socket_name())?;
        (peer == client.server).then(|| ClientServer {
            server: client.server,
            birth,
            socket_path: client.socket.to_owned(),
            socket_stamp: stamp,
        })
    }

    /// Detach the console's client `pid` on `tty` from the row's session, when the census shows
    /// it as the only client of that terminal on the server that answers now.
    pub(super) async fn detach(&self, registration: &Registration, pid: u32, tty: &str) -> bool {
        let Some(mux_name) = self.with_session(registration, |row| match row.get("muxName") {
            Some(Value::String(units)) => String::from_utf16_lossy(units),
            _ => String::new(),
        }) else {
            return false;
        };
        let (Some((server, path)), Some(text)) =
            (self.server_now().await, self.host().clients().await)
        else {
            return false;
        };
        let attached = census(&text).is_some_and(|clients| {
            only(&clients, pid, tty).is_some_and(|client| {
                client.session == mux_name && client.server == server && client.socket == path
            })
        });
        attached && self.host().detach(tty).await
    }

    /// Whether tmux was read and lists no client with this process or terminal.
    pub(super) async fn gone(&self, registration: &Registration, pid: u32, tty: &str) -> bool {
        if self.placed(registration).is_none() {
            return false;
        }
        let Some(text) = self.host().clients().await else {
            return false;
        };
        census(&text).is_some_and(|clients| {
            !clients
                .iter()
                .any(|client| client.pid == pid || client.tty == tty || client.name == tty)
        })
    }
}
