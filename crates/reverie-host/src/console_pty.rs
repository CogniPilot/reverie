//! Stop a direct PTY child without taking over node-pty's wait/reap duty.

use crate::proc_stat;
use nix::{
    sys::signal::{Signal as GroupSignal, killpg},
    unistd::{Pid as GroupPid, getpgrp},
};
use reverie_core::pane_end::{self, Own, PaneTarget, ProcStat};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    process::{Pid, PidfdFlags, Signal, getpid, pidfd_open, pidfd_send_signal},
};
use std::{io::ErrorKind, sync::Arc, time::Duration};
use tokio::time::{Instant, sleep_until};

const GRACE: Duration = Duration::from_millis(100);
const POLL: Duration = Duration::from_millis(10);

/// The original, process-local stop authority captured at PTY spawn.
pub struct ConsolePty {
    target: PaneTarget,
    owner: i32,
    child: OwnedFd,
}

impl ConsolePty {
    /// Capture a live child of this console. Never acquire this from a saved PID.
    pub fn capture(pid: i32) -> Option<Self> {
        let owner = getpid().as_raw_pid();
        let own = Own {
            pid: owner,
            pgid: Some(getpgrp().as_raw()),
        };
        let target = pane_end::verify_target(pid, Some(owner), own, proc_stat::read)?;
        let child = pidfd_open(Pid::from_raw(pid)?, PidfdFlags::empty()).ok()?;
        let pty = Self {
            target,
            owner,
            child,
        };
        pty.active().map(|_| pty)
    }

    fn active(&self) -> Option<ProcStat> {
        let now = proc_stat::read(self.target.pid)?;
        let mut fd = [PollFd::new(&self.child, PollFlags::IN)];
        (now.start_time == self.target.start_time
            && now.ppid == self.owner
            && !now.exited
            && poll(&mut fd, Some(&Timespec::default())).ok()? == 0)
            .then_some(now)
    }

    /// Whether the console still owns this live child.
    pub fn current(&self) -> bool {
        self.active().is_some()
    }

    /// Once the original exit callback has fired, confirm the old process was reaped.
    pub fn reaped(&self) -> bool {
        match proc_stat::read_checked(self.target.pid) {
            Ok(stat) => stat.start_time != self.target.start_time,
            Err(error) => error.kind() == ErrorKind::NotFound,
        }
    }

    /// Send TERM to the exact child and reserve at most one later escalation.
    pub fn begin_stop(self: &Arc<Self>) -> Option<PtyStop> {
        let now = self.active()?;
        let group = now.pgid == self.target.pid;
        // The child may exit between the last read and TERM. The later attempt
        // will observe that exit and never signal a new process.
        let _ = pidfd_send_signal(&self.child, Signal::TERM);
        Some(PtyStop {
            child: Arc::clone(self),
            deadline: Instant::now() + GRACE,
            group,
        })
    }

    /// Wait a single grace interval for the pinned child to cease running.
    pub async fn wait_for_exit(&self) {
        let deadline = Instant::now() + GRACE;
        while self.current() && Instant::now() < deadline {
            sleep_until((Instant::now() + POLL).min(deadline)).await;
        }
    }

    fn force(&self, group: bool) -> bool {
        let Some(now) = self.active() else {
            return false;
        };
        if group && now.pgid == self.target.pid && now.pgid != getpgrp().as_raw() {
            // The existing group effect requires the pinned child to still lead
            // that group on the last observation. The individual signal below
            // always addresses the pidfd rather than a reusable number.
            return killpg(GroupPid::from_raw(now.pgid), GroupSignal::SIGKILL).is_ok();
        }
        pidfd_send_signal(&self.child, Signal::KILL).is_ok()
    }
}

/// One escalation after the TERM grace period, bound to the original child.
pub struct PtyStop {
    child: Arc<ConsolePty>,
    deadline: Instant,
    group: bool,
}

impl PtyStop {
    /// Consume the escalation and recheck the original child at the effect boundary.
    pub fn force(self) -> bool {
        Instant::now() >= self.deadline && self.child.force(self.group)
    }
}

#[cfg(test)]
mod tests;
