//! Original-issuance proof for an Office-issued Docker viewer pane.
//! Holding one grants no create, launch, signal, input or provider authority.
//! A proof that has seen foreign evidence never confirms again.
use super::{
    Command, Identity, Observation, ViewerKind,
    process::{MAX_PID, Pins},
};

/// Live observations and the caller's own currency, each read when asked.
pub trait Witness {
    /// The requester's own admission. Its refusal never retires the proof.
    fn admitted(&mut self) -> bool;
    /// The registered row, its placement and the socket name are unchanged.
    fn scope(&mut self) -> bool;
    /// Qualified facts of one process in the caller's PID namespace.
    fn process(&mut self, pid: u32) -> Option<Observation>;
    /// The physical stamp of the Office tmux socket.
    fn socket(&mut self) -> Option<String>;
}

/// What the Office issued: the confirmed vector, its pane and the server.
pub struct Issue<'a> {
    pub command: Command,
    pub pane: u32,
    pub server: u32,
    pub socket_path: &'a str,
    pub socket_name: &'a str,
    pub mux_name: &'a str,
}

/// The server and socket a separately observed local client is attached to.
pub struct ClientServer {
    pub server: u32,
    pub birth: String,
    pub socket_path: String,
    pub socket_stamp: String,
}

pub struct Pane {
    command: Command,
    pane: u32,
    server_pid: u32,
    server: Identity,
    process: Identity,
    pins: Pins,
    socket_path: String,
    socket_stamp: String,
    docker_observed: bool,
    invalid: bool,
}

impl Pane {
    /// Mints the proof from two bracketed reads of the pane and its server
    /// between two reads of the socket. Any disagreement issues nothing.
    pub fn capture(issue: Issue<'_>, witness: &mut impl Witness) -> Option<Self> {
        if !process_id(issue.pane)
            || !process_id(issue.server)
            || issue.pane == issue.server
            || !socket_name(issue.socket_name)
            || !mux_name(issue.mux_name)
        {
            return None;
        }
        let stamp = witness.socket()?;
        let a = witness.process(issue.pane)?;
        let s = witness.process(issue.server)?;
        let b = witness.process(issue.pane)?;
        let t = witness.process(issue.server)?;
        if !s.is_server() || !t.is_server() {
            return None;
        }
        let (argv, shell) = (issue.command.argv(), issue.command.shell());
        let (first, last) = (a.kind(argv, shell)?, b.kind(argv, shell)?);
        let pins = b.pins();
        let born = |seen: &Observation| seen.identity().parent == issue.server;
        let stable = born(&a)
            && born(&b)
            && a.identity() == b.identity()
            && s.identity() == t.identity()
            && a.identity().namespace == s.identity().namespace
            && a.identity().self_birth == s.identity().self_birth
            && [&a, &s, &t].into_iter().all(|seen| seen.has_pins(&pins))
            && !(first == ViewerKind::Docker && last != ViewerKind::Docker);
        if !stable || !witness.scope() || witness.socket()? != stamp {
            return None;
        }
        Some(Self {
            pane: issue.pane,
            server_pid: issue.server,
            server: t.identity().clone(),
            process: b.identity().clone(),
            pins,
            socket_path: issue.socket_path.to_owned(),
            socket_stamp: stamp,
            docker_observed: last == ViewerKind::Docker,
            invalid: false,
            command: issue.command,
        })
    }

    /// Deny-only currency of the original issuance and its server. It never
    /// proves a live pane.
    pub fn issued(&mut self, witness: &mut impl Witness) -> bool {
        witness.admitted()
            && self.retained(|pane| pane.server_current(witness)).is_some()
            && witness.admitted()
    }

    /// Denial-only join with a separately observed local client census, read
    /// between two currency checks. Matching scalars never prove a client or
    /// permit attachment, and a foreign scope does not retire the proof.
    pub fn client_server(
        &mut self,
        witness: &mut impl Witness,
        scope: impl FnOnce() -> Option<ClientServer>,
    ) -> bool {
        if !self.issued(witness) {
            return false;
        }
        let paired = scope().is_some_and(|scope| {
            scope.server == self.server_pid
                && scope.birth == self.server.birth
                && scope.socket_path == self.socket_path
                && scope.socket_stamp == self.socket_stamp
        });
        paired && self.issued(witness)
    }

    /// Deny-only currency of the original server alone, whatever became of the pane: a
    /// dead pane may be launched again under it, and that launch takes a proof of its own.
    /// It retires nothing.
    pub fn server(&self, witness: &mut impl Witness) -> bool {
        witness.admitted() && self.server_current(witness).is_some() && witness.admitted()
    }

    /// Only the exact pinned Docker executable and vector qualify attachment.
    /// The original shell or wrapper keeps the proof without being ready.
    pub fn attachable(&mut self, witness: &mut impl Witness) -> bool {
        if !self.issued(witness) {
            return false;
        }
        let Some(ready) = self.retained(|pane| pane.viewer_current(witness)) else {
            return false;
        };
        self.issued(witness) && ready
    }

    /// One foreign or unreadable observation retires the proof for good.
    fn retained<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if self.invalid {
            return None;
        }
        let seen = read(self);
        self.invalid = seen.is_none();
        seen
    }

    fn server_current(&self, witness: &mut impl Witness) -> Option<()> {
        if !witness.scope() || witness.socket()? != self.socket_stamp {
            return None;
        }
        let a = witness.process(self.server_pid)?;
        let b = witness.process(self.server_pid)?;
        let same = |seen: &Observation| {
            seen.is_server() && *seen.identity() == self.server && seen.has_pins(&self.pins)
        };
        (same(&a) && same(&b) && witness.scope() && witness.socket()? == self.socket_stamp)
            .then_some(())
    }

    fn viewer_current(&mut self, witness: &mut impl Witness) -> Option<bool> {
        if !witness.scope() {
            return None;
        }
        let a = witness.process(self.pane)?;
        let b = witness.process(self.pane)?;
        let same =
            |seen: &Observation| *seen.identity() == self.process && seen.has_pins(&self.pins);
        if !same(&a) || !same(&b) {
            return None;
        }
        let (argv, shell) = (self.command.argv(), self.command.shell());
        let (Some(first), Some(last)) = (a.kind(argv, shell), b.kind(argv, shell)) else {
            // The original shell, read between its arguments and its executable while it
            // execs Docker, reads as neither. It is the same process and not ready yet. Once
            // Docker has run, nothing else may.
            return (!self.docker_observed && witness.scope()).then_some(false);
        };
        let (first, last) = (first == ViewerKind::Docker, last == ViewerKind::Docker);
        let ready = first && last;
        // Docker never gives the pane back to the shell that started it.
        let reverted = (self.docker_observed || first) && !ready;
        if reverted {
            return None;
        }
        self.docker_observed |= first || last;
        witness.scope().then_some(ready)
    }
}

fn process_id(value: u32) -> bool {
    (2..=MAX_PID).contains(&value)
}

fn socket_name(value: &str) -> bool {
    (1..=100).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn mux_name(value: &str) -> bool {
    value.strip_prefix("reverie-").is_some_and(|name| {
        (1..=100).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    })
}

#[cfg(test)]
mod tests;
