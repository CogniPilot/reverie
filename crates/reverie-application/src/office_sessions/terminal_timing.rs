//! Application-owned launch and compaction deadlines, independent of Node callbacks.
use crate::deadline::Deadline;
use reverie_core::session_terminal::{
    LaunchSettle, LaunchSettleOutcome, SessionTerminal,
    context::{CompactionExpiry, CompactionReport},
};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Default)]
pub struct TerminalTiming {
    launch: Option<watch::Sender<()>>,
    compaction: Option<watch::Sender<()>>,
}

pub struct LaunchStart {
    pub restored: bool,
    pub external: bool,
    pub detects_work: bool,
    pub now: f64,
    pub monotonic: f64,
}

pub struct LaunchSettlement {
    attempt: LaunchSettle,
    deadline: Deadline,
}

impl LaunchSettlement {
    pub async fn wait(&self) -> bool {
        self.deadline.wait().await
    }
}

pub struct CompactionTimeout {
    attempt: CompactionExpiry,
    deadline: Option<Deadline>,
}

impl CompactionTimeout {
    pub fn take_deadline(&mut self) -> Option<Deadline> {
        self.deadline.take()
    }
}

impl TerminalTiming {
    pub fn cancel_launch(&mut self) {
        self.launch = None;
    }

    pub fn cancel_compaction(&mut self) {
        self.compaction = None;
    }

    pub fn cancel_all(&mut self) {
        self.cancel_launch();
        self.cancel_compaction();
    }

    pub fn arm_launch(
        &mut self,
        terminal: &mut SessionTerminal,
        start: LaunchStart,
    ) -> Option<LaunchSettlement> {
        self.cancel_launch();
        let attempt = terminal.arm_launch_settle(
            start.restored,
            start.external,
            start.detects_work,
            start.now,
            start.monotonic,
        )?;
        Some(self.schedule_launch(attempt))
    }

    pub fn arm_shell(
        &mut self,
        terminal: &mut SessionTerminal,
        monotonic: f64,
    ) -> Option<LaunchSettlement> {
        self.cancel_launch();
        let attempt = terminal.arm_shell_settle(monotonic)?;
        Some(self.schedule_launch(attempt))
    }

    fn schedule_launch(&mut self, attempt: LaunchSettle) -> LaunchSettlement {
        let (cancel, deadline) =
            Deadline::start(Duration::from_millis(u64::from(attempt.delay_ms())));
        self.launch = Some(cancel);
        LaunchSettlement { attempt, deadline }
    }

    pub fn finish_launch(
        &mut self,
        terminal: &mut SessionTerminal,
        settle: &LaunchSettlement,
        busy: bool,
        working: bool,
        detects_work: bool,
        monotonic: f64,
    ) -> Option<LaunchSettleOutcome> {
        let outcome = terminal.finish_launch_settle(
            &settle.attempt,
            busy,
            working,
            detects_work,
            monotonic,
        )?;
        self.cancel_launch();
        Some(outcome)
    }

    pub fn note_compaction(
        &mut self,
        terminal: &mut SessionTerminal,
        report: CompactionReport,
        now: f64,
        monotonic: f64,
    ) -> bool {
        let changed = terminal.note_compaction(report, now, monotonic);
        if terminal.compacting_since().is_none() {
            self.cancel_compaction();
        }
        changed
    }

    pub fn arm_compaction(
        &mut self,
        terminal: &SessionTerminal,
        monotonic: f64,
    ) -> Option<CompactionTimeout> {
        if self.compaction.is_some() {
            return None;
        }
        let (attempt, delay) = terminal.compaction_expiry(monotonic)?;
        let (cancel, deadline) = Deadline::start(delay);
        self.compaction = Some(cancel);
        Some(CompactionTimeout {
            attempt,
            deadline: Some(deadline),
        })
    }

    pub fn expire_compaction(
        &mut self,
        terminal: &mut SessionTerminal,
        expiry: &CompactionTimeout,
        monotonic: f64,
    ) -> bool {
        let expired = terminal.expire_compaction(&expiry.attempt, monotonic);
        if expired {
            self.cancel_compaction();
        }
        expired
    }
}

#[cfg(test)]
mod tests;
