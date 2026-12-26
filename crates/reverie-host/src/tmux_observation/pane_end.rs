//! End a terminal session: its pane process, that process's descendants and the tmux
//! session itself, signalling only processes verified under the pane (`reverie_core::pane_end`).
//!
//! In order: the descendants get SIGTERM, a moment to exit, and SIGKILL after the tree is
//! read again; a pane that leads its own process group gets the group signals; the session is
//! killed by name; the pane process gets SIGKILL. Every process signalled must then be gone.
//! An end bound to one pane process (`only`) touches nothing unless that process is the
//! session's live pane, never kills the session by name, and is confirmed only once tmux shows
//! the pane dead or gone.
use super::{DIAGNOSTIC_BYTES, absent_socket, liveness, run, server_pid};
use crate::{
    proc_stat::read as read_stat,
    tmux_client::{EffectOutcome, guarded, issue},
};
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use reverie_contracts::tmux_panes::{self, Liveness};
use reverie_core::{
    pane_end::{self, Own, PaneTarget},
    terminal_reconcile::local_name_fragment,
};
use std::{
    collections::HashMap,
    fs,
    time::{Duration, Instant},
};

/// How long the descendants get to exit on SIGTERM before the tree is read again.
const DESCENDANTS_WAIT: Duration = Duration::from_millis(200);
/// How long a pane's process group gets to exit on SIGTERM.
const GROUP_WAIT: Duration = Duration::from_millis(100);
/// How long every signalled process gets to be gone at the end.
const GONE_WAIT: Duration = Duration::from_millis(2_000);
const POLL: Duration = Duration::from_millis(10);
/// The most `/proc` entries one read of the process tree looks at.
const MAX_PROCESSES: usize = 65_536;
const SESSION_IDENTITY: &str = "#{pid} #{session_id} #{session_name}";

/// What ending a session came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneEnd {
    /// Nothing was done: the name is not an Office session, or it is the session this
    /// process runs in.
    Refused,
    /// An end bound to one pane process found another process, or none: nothing was signalled.
    Unverified,
    /// Something was signalled, but a process outlived the wait, or an end bound to one pane
    /// process did not see that pane dead or gone afterwards.
    Unconfirmed,
    Ended,
}

fn own() -> Own {
    let pid = i32::try_from(std::process::id()).unwrap_or(i32::MAX);
    Own {
        pid,
        pgid: read_stat(pid).map(|stat| stat.pgid),
    }
}

/// Whether `pid` is still the process it was when it was read: running under that start time.
fn running(pid: i32, start_time: u64) -> bool {
    read_stat(pid).is_some_and(|stat| stat.start_time == start_time && !stat.exited)
}

/// Every process's parent, read from `/proc` now, as a parent-to-children map.
fn children() -> HashMap<i32, Vec<i32>> {
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return children;
    };
    for entry in entries.flatten().take(MAX_PROCESSES) {
        let pid = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok());
        if let Some((pid, stat)) = pid.and_then(|pid| Some((pid, read_stat(pid)?))) {
            children.entry(stat.ppid).or_default().push(pid);
        }
    }
    children
}

/// The descendants of the target as the process table holds them now.
async fn descendants(target: &PaneTarget) -> Vec<i32> {
    let pid = target.pid;
    tokio::task::spawn_blocking(move || pane_end::descendants(pid, &children()))
        .await
        .unwrap_or_default()
}

fn signal(pid: i32, signal: Signal) -> bool {
    kill(Pid::from_raw(pid), signal).is_ok()
}

/// Wait until none of `processes` runs, for at most `wait`. The ones still running.
async fn gone(processes: &[(i32, u64)], wait: Duration) -> Vec<i32> {
    let deadline = Instant::now() + wait;
    loop {
        let left: Vec<_> = processes
            .iter()
            .filter(|(pid, start)| running(*pid, *start))
            .map(|(pid, _)| *pid)
            .collect();
        if left.is_empty() || Instant::now() >= deadline {
            return left;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// The verified live pane of session `name`: read twice, the same process both times.
async fn live_target(socket: &str, name: &str, own: Own) -> Option<PaneTarget> {
    let Liveness::Live(pid) = tmux_panes::liveness(liveness(socket).await.as_deref(), name) else {
        return None;
    };
    let target = pane_end::verify_target(pid, server_pid(socket).await, own, read_stat)?;
    let again = tmux_panes::liveness(liveness(socket).await.as_deref(), name);
    (again == Liveness::Live(pid) && pane_end::same_process(&target, read_stat)).then_some(target)
}

/// SIGTERM to the descendants, a moment to exit, then SIGKILL to the descendants found now.
/// Every process signalled, with its start time.
async fn end_descendants(
    target: &PaneTarget,
    own: Own,
    current: &(dyn Fn() -> bool + Sync),
) -> Vec<(i32, u64)> {
    let first = descendants(target).await;
    if first.is_empty() || !current() {
        return Vec::new();
    }
    let term = pane_end::signal_descendants(target, &first, own, read_stat, |pid| {
        signal(pid, Signal::SIGTERM)
    });
    let bound: Vec<(i32, u64)> = term
        .bound
        .iter()
        .filter_map(|pid| Some((*pid, read_stat(*pid)?.start_time)))
        .collect();
    gone(&bound, DESCENDANTS_WAIT).await;
    let again = if pane_end::same_process(target, read_stat) {
        descendants(target).await
    } else {
        Vec::new()
    };
    if current() {
        pane_end::signal_descendants(target, &again, own, read_stat, |pid| {
            signal(pid, Signal::SIGKILL)
        });
    }
    bound
}

/// Whether tmux says no server runs on `socket`: its socket is gone or nothing accepts on it.
async fn server_gone(socket: &str) -> bool {
    let Ok(output) = run(
        socket,
        &["list-sessions"],
        DIAGNOSTIC_BYTES,
        DIAGNOSTIC_BYTES,
    )
    .await
    else {
        return false;
    };
    let not_running = std::str::from_utf8(&output.diagnostic)
        .ok()
        .and_then(|message| message.strip_prefix("no server running on "))
        .and_then(|message| message.strip_suffix('\n'))
        .is_some_and(|path| path.starts_with('/') && path.rsplit('/').next() == Some(socket));
    output.status.code() == Some(1)
        && output.bytes.is_empty()
        && (not_running || absent_socket(&output.diagnostic, socket))
}

/// Whether tmux shows the session's pane dead or the session gone within [`GONE_WAIT`]. tmux
/// learns of a pane's exit after the process is gone, so the first read may still show it live.
/// A server that exited with its last session counts as showing it gone.
async fn pane_gone(socket: &str, name: &str) -> bool {
    let deadline = Instant::now() + GONE_WAIT;
    loop {
        let pane = tmux_panes::liveness(liveness(socket).await.as_deref(), name);
        if matches!(pane, Liveness::Dead | Liveness::Missing) {
            return true;
        }
        // The server exits with its last session; a socket confirmed absent holds no pane.
        if pane == Liveness::Unreadable && server_gone(socket).await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Process `pid` and its descendants as the process table holds them now, each with its start
/// time; empty when `pid` is gone. Reads only.
pub async fn process_tree(pid: i32) -> Vec<(i32, u64)> {
    let Some(root) = read_stat(pid).filter(|stat| !stat.exited) else {
        return Vec::new();
    };
    let found = tokio::task::spawn_blocking(move || pane_end::descendants(pid, &children()))
        .await
        .unwrap_or_default();
    std::iter::once((pid, root.start_time))
        .chain(
            found
                .into_iter()
                .filter_map(|pid| Some((pid, read_stat(pid)?.start_time))),
        )
        .collect()
}

/// Which of `processes` still run as the same process: the same pid and start time.
pub fn still_running(processes: &[(i32, u64)]) -> Vec<(i32, u64)> {
    processes
        .iter()
        .copied()
        .filter(|(pid, start_time)| running(*pid, *start_time))
        .collect()
}

/// Whether `name` is the tmux session this process runs inside of, which is never ended.
pub fn runs_inside(name: &str) -> bool {
    std::env::var("REVERIE_MUX_NAME").is_ok_and(|current| current == name)
}

/// End session `name` on `socket`. With `only`, end it only while its live pane is that
/// process, and leave the session itself to tmux.
pub async fn end_pane(socket: &str, name: &str, only: Option<i32>) -> PaneEnd {
    end_pane_if(socket, name, only, &|| true).await
}

/// End the captured pane while its caller still owns the registration.
pub async fn end_pane_if(
    socket: &str,
    name: &str,
    only: Option<i32>,
    current: &(dyn Fn() -> bool + Sync),
) -> PaneEnd {
    if local_name_fragment(name).is_none() || runs_inside(name) {
        return PaneEnd::Refused;
    }
    let own = own();
    let Some(stamp) = session_identity(socket, name).await else {
        return missing_end(socket, name, only.is_some()).await;
    };
    let target = live_target(socket, name, own).await;
    if only.is_some() && target.map(|target| target.pid) != only
        || session_identity(socket, name).await.as_ref() != Some(&stamp)
        || !current()
    {
        return PaneEnd::Unverified;
    }
    let mut signalled = Vec::new();
    if let Some(target) = &target {
        signalled.push((target.pid, target.start_time));
        signalled.extend(end_descendants(target, own, current).await);
        if target.own_group && current() && pane_end::same_process(target, read_stat) {
            signal(-target.pid, Signal::SIGTERM);
            gone(&signalled[..1], GROUP_WAIT).await;
            if current() && pane_end::same_process(target, read_stat) {
                signal(-target.pid, Signal::SIGKILL);
            }
        }
    }
    let killed = only.is_some() || kill_selected_session(socket, name, &stamp, current).await;
    if let Some(target) = &target
        && current()
        && pane_end::same_process(target, read_stat)
    {
        signal(target.pid, Signal::SIGKILL);
    }
    let survivors = gone(&signalled, GONE_WAIT).await;
    if !survivors.is_empty() {
        let _ = reverie_diagnostics::stderr(
            format!(
                "[office-terminals] {} process(es) still alive after ending {name}: {survivors:?}\n",
                survivors.len()
            )
            .as_bytes(),
        );
        return PaneEnd::Unconfirmed;
    }
    if !current() || (!killed || only.is_some()) && !pane_gone(socket, name).await {
        return PaneEnd::Unconfirmed;
    }
    PaneEnd::Ended
}

/// A legacy viewer disconnection ends only its Office-local tmux session.
pub async fn detach_session_if(
    socket: &str,
    name: &str,
    current: &(dyn Fn() -> bool + Sync),
) -> PaneEnd {
    if local_name_fragment(name).is_none() || runs_inside(name) {
        return PaneEnd::Refused;
    }
    let Some(stamp) = session_identity(socket, name).await else {
        return missing_end(socket, name, false).await;
    };
    if kill_selected_session(socket, name, &stamp, current).await {
        PaneEnd::Ended
    } else {
        PaneEnd::Unconfirmed
    }
}

async fn missing_end(socket: &str, name: &str, strict: bool) -> PaneEnd {
    if strict {
        PaneEnd::Unverified
    } else if pane_gone(socket, name).await {
        PaneEnd::Ended
    } else {
        PaneEnd::Unconfirmed
    }
}

async fn session_identity(socket: &str, name: &str) -> Option<String> {
    let target = format!("={name}:");
    let output = run(
        socket,
        &["display-message", "-p", "-t", &target, SESSION_IDENTITY],
        DIAGNOSTIC_BYTES,
        DIAGNOSTIC_BYTES,
    )
    .await
    .ok()?;
    let stamp = std::str::from_utf8(&output.bytes)
        .ok()?
        .strip_suffix('\n')?;
    let mut parts = stamp.split(' ');
    let server = parts.next()?.parse::<u32>().ok()?;
    let id = parts.next()?.strip_prefix('$')?;
    (output.status.success()
        && server > 0
        && !id.is_empty()
        && id.bytes().all(|digit| digit.is_ascii_digit())
        && parts.next() == Some(name)
        && parts.next().is_none())
    .then(|| stamp.to_owned())
}

async fn kill_selected_session(
    socket: &str,
    name: &str,
    stamp: &str,
    current: &(dyn Fn() -> bool + Sync),
) -> bool {
    let target = format!("={name}:");
    let check = format!("#{{==:{SESSION_IDENTITY},{stamp}}}");
    let action = format!("kill-session -t ={name} ; display-message -p pane-applied");
    let issued = guarded(socket, &target, &check, &action)
        .filter(|_| current())
        .and_then(|command| issue(command, None, true));
    match issued {
        Some(issued) => issued.outcome().await == EffectOutcome::Applied,
        None => false,
    }
}

#[cfg(test)]
mod tests;
