//! Which processes ending a terminal pane may signal.
//!
//! A pane is ended by signalling its process and that process's descendants. Every process id
//! is a guess until it is checked: a dead pane keeps its old pane pid under `remain-on-exit`, and
//! that pid may since belong to a sibling pane of the same server or to anything else. So only
//! a pane process whose parent is the tmux server is a target, and a descendant is signalled
//! only while it and every process between it and the pane are the same processes (pid, parent
//! and start time) that were bound when the tree was read. The reads of `/proc` come from the
//! caller; this module decides.
//!
//! The incident these rules answer: on 2026-10-20 the console cleaned up one exited session,
//! and 290 ms later every pane of the shared tmux server was gone with the server itself. Its
//! kill then fell back from tmux's pane pid to the stored row pid and signalled that pid's
//! descendants and group. A stored pid equal to the server's terms every pane and then the
//! server; a zero walks every process of the machine. Hence: no fallback to a stored pid, a
//! target only while tmux shows the exactly named session's one pane live on both sides of the
//! `/proc` read, a group only when the pane leads it, and a start-time check before every
//! later signal. Without a verified pane only the exact-name `kill-session` ends a session.
//! What stays unprovable without pidfds is the gap between a check and its signal; each check
//! sits immediately before its signal.
use std::collections::{HashMap, HashSet};

/// The deepest descendant walk, in generations below the pane.
pub const MAX_DEPTH: usize = 10;
/// The most descendants one walk returns.
pub const MAX_NODES: usize = 500;

/// What `/proc/PID/stat` says of one process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcStat {
    pub ppid: i32,
    pub pgid: i32,
    pub start_time: u64,
    /// Whether the process has exited and waits to be reaped, or is being reaped.
    pub exited: bool,
}

impl ProcStat {
    /// The fields of a `/proc/PID/stat` line. The command name may hold spaces and
    /// parentheses, so the fields are counted from the last `)`.
    pub fn parse(raw: &str) -> Option<Self> {
        let close = raw.rfind(')')?;
        let mut fields = raw.get(close + 2..)?.split_whitespace();
        let state = fields.next()?;
        let ppid = fields.next()?.parse().ok()?;
        let pgid = fields.next()?.parse().ok()?;
        // Field 22 of the line, the 20th after the state: the start time in clock ticks.
        let start_time = fields.nth(16)?.parse().ok()?;
        Some(Self {
            ppid,
            pgid,
            start_time,
            exited: matches!(state, "Z" | "X"),
        })
    }
}

/// The processes that must never be signalled: this process and its group.
#[derive(Clone, Copy, Debug)]
pub struct Own {
    pub pid: i32,
    pub pgid: Option<i32>,
}

impl Own {
    fn is(&self, pid: i32) -> bool {
        pid == self.pid || Some(pid) == self.pgid
    }
}

/// A pane process verified as a child of the tmux server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaneTarget {
    pub pid: i32,
    pub start_time: u64,
    /// The pane leads a process group of its own, so the group may be signalled.
    pub own_group: bool,
}

/// `pid` as the target of a pane end, when it is a live child of the server `server`.
pub fn verify_target(
    pid: i32,
    server: Option<i32>,
    own: Own,
    stat: impl Fn(i32) -> Option<ProcStat>,
) -> Option<PaneTarget> {
    let server = server.filter(|server| *server > 1)?;
    if pid <= 1 || pid == server || own.is(pid) {
        return None;
    }
    let found = stat(pid).filter(|found| found.ppid == server && !found.exited)?;
    let own_group =
        found.pgid == pid && found.pgid != server && !own.is(found.pgid) && found.pgid > 1;
    Some(PaneTarget {
        pid,
        start_time: found.start_time,
        own_group,
    })
}

/// Whether the target is still the process it was when it was verified.
pub fn same_process(target: &PaneTarget, stat: impl Fn(i32) -> Option<ProcStat>) -> bool {
    stat(target.pid).is_some_and(|now| now.start_time == target.start_time && !now.exited)
}

/// The descendants of `pid` in a parent-to-children map, nearest first, at most
/// [`MAX_DEPTH`] generations and [`MAX_NODES`] processes. A map read at one moment can
/// still hold a cycle, which is walked once.
pub fn descendants(pid: i32, children: &HashMap<i32, Vec<i32>>) -> Vec<i32> {
    let mut found = Vec::new();
    let mut seen = HashSet::from([pid]);
    let mut frontier = vec![pid];
    for _ in 0..MAX_DEPTH {
        let unseen = frontier
            .iter()
            .flat_map(|parent| children.get(parent).into_iter().flatten())
            .copied()
            .filter(|child| seen.insert(*child));
        let next: Vec<i32> = unseen.take(MAX_NODES - found.len()).collect();
        found.extend_from_slice(&next);
        if next.is_empty() || found.len() >= MAX_NODES {
            break;
        }
        frontier = next;
    }
    found
}

/// One descendant as it was bound under the target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Descendant {
    pub pid: i32,
    pub ppid: i32,
    pub start_time: u64,
}

/// What signalling one generation of descendants did.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Signalled {
    /// Every descendant bound under the target, in the order they were read.
    pub bound: Vec<i32>,
    /// The descendants that were sent the signal.
    pub signalled: Vec<i32>,
    /// Ids that were read but not signalled: never bound, or no longer the bound process.
    pub skipped: usize,
}

/// Bind each of `pids` whose parent is the target or a process bound before it, in order.
fn bind(
    root: &PaneTarget,
    pids: &[i32],
    own: Own,
    stat: &impl Fn(i32) -> Option<ProcStat>,
) -> Vec<Descendant> {
    let mut bound: Vec<Descendant> = Vec::new();
    for pid in pids {
        let pid = *pid;
        if pid <= 1 || pid == root.pid || own.is(pid) || bound.iter().any(|d| d.pid == pid) {
            continue;
        }
        let Some(found) = stat(pid) else {
            continue;
        };
        if found.ppid != root.pid && !bound.iter().any(|d| d.pid == found.ppid) {
            continue;
        }
        bound.push(Descendant {
            pid,
            ppid: found.ppid,
            start_time: found.start_time,
        });
    }
    bound
}

/// Whether `descendant` and every bound process between it and the target are still the
/// processes that were bound, and the target is still the target.
fn verified(
    descendant: &Descendant,
    root: &PaneTarget,
    bound: &[Descendant],
    stat: &impl Fn(i32) -> Option<ProcStat>,
) -> bool {
    let mut seen = HashSet::new();
    let mut current = Some(*descendant);
    while let Some(link) = current {
        if !seen.insert(link.pid) {
            return false;
        }
        let Some(now) = stat(link.pid) else {
            return false;
        };
        if now.start_time != link.start_time || now.ppid != link.ppid {
            return false;
        }
        if link.ppid == root.pid {
            return same_process(root, stat);
        }
        current = bound.iter().find(|d| d.pid == link.ppid).copied();
    }
    false
}

/// Send `signal` to each of `pids` that is a verified descendant of the target, deepest
/// first. `kill` sends one signal and reports whether it was delivered.
pub fn signal_descendants(
    root: &PaneTarget,
    pids: &[i32],
    own: Own,
    stat: impl Fn(i32) -> Option<ProcStat>,
    mut kill: impl FnMut(i32) -> bool,
) -> Signalled {
    let bound = bind(root, pids, own, &stat);
    let mut result = Signalled {
        bound: bound.iter().map(|d| d.pid).collect(),
        skipped: pids.len() - bound.len(),
        ..Signalled::default()
    };
    for descendant in bound.iter().rev() {
        if !verified(descendant, root, &bound, &stat) {
            result.skipped += 1;
            continue;
        }
        if kill(descendant.pid) {
            result.signalled.push(descendant.pid);
        }
    }
    result
}

#[cfg(test)]
mod tests;
