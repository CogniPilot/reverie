//! Schedule observations of the Office's own recorded, unsent composer lines.
//! The core ledger remains the only source of a candidate; a timer grants no input.
use crate::deadline::Deadline;
use reverie_core::session_terminal::{
    SessionTerminal,
    office_text::{OfficeComposerLook, SweepTicket},
};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Default)]
pub struct ComposerSweep {
    timer: Option<watch::Sender<()>>,
}

pub struct ScheduledSweep {
    ticket: SweepTicket,
    deadline: Deadline,
}

impl ScheduledSweep {
    pub fn into_parts(self) -> (u32, u64, Deadline) {
        (self.ticket.id, self.ticket.delay_ms, self.deadline)
    }
}

impl ComposerSweep {
    pub fn note_text(
        &mut self,
        terminal: &mut SessionTerminal,
        text: &[u16],
        seen: bool,
        now: u64,
    ) -> Option<ScheduledSweep> {
        let ticket = terminal.note_office_composer_text(text, seen, now)?;
        Some(self.schedule(ticket))
    }

    pub fn note_outcome(
        &mut self,
        terminal: &mut SessionTerminal,
        text: &[u16],
        submitted: bool,
        now: u64,
    ) -> Option<ScheduledSweep> {
        if submitted {
            self.timer = None;
        }
        let ticket = terminal.note_office_composer_outcome(text, submitted, now)?;
        Some(self.schedule(ticket))
    }

    pub fn begin(
        &mut self,
        terminal: &mut SessionTerminal,
        id: u32,
        now: u64,
    ) -> Option<OfficeComposerLook> {
        let visit = terminal.begin_office_composer_sweep(id, now)?;
        self.timer = None;
        Some(visit)
    }

    pub fn finish(
        &mut self,
        terminal: &mut SessionTerminal,
        id: u32,
        attempted: bool,
        now: u64,
    ) -> Option<ScheduledSweep> {
        let ticket = terminal.finish_office_composer_sweep(id, attempted, now)?;
        Some(self.schedule(ticket))
    }

    pub fn cancel(&mut self, terminal: &mut SessionTerminal) {
        terminal.cancel_office_composer_sweep();
        self.timer = None;
    }

    fn schedule(&mut self, ticket: SweepTicket) -> ScheduledSweep {
        let (timer, deadline) = Deadline::start(Duration::from_millis(ticket.delay_ms));
        self.timer = Some(timer);
        ScheduledSweep { ticket, deadline }
    }
}

#[cfg(test)]
mod tests;
