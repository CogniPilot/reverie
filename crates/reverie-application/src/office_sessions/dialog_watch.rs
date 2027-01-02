//! Dialog evidence and cancellable deadlines owned by the native session service.
use crate::deadline::Deadline;
use reverie_core::{
    session_terminal::dialog::{DialogWake, PaneDialogWatch},
    terminal_composer::{MAX_SCREEN_UNITS, decode},
};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Clone)]
pub struct ScheduledDialog {
    id: u32,
    delay_ms: u64,
    deadline: Deadline,
}

impl ScheduledDialog {
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn delay_ms(&self) -> u64 {
        self.delay_ms
    }
    pub fn into_parts(self) -> (u32, u64, Deadline) {
        (self.id, self.delay_ms, self.deadline)
    }
}

struct Timer {
    scheduled: ScheduledDialog,
    // Retaining this sender is the native authority for the original deadline.
    _cancel: watch::Sender<()>,
}

pub struct DialogPoll {
    pub next: Option<ScheduledDialog>,
    pub capture: Option<u32>,
}

#[derive(Default)]
pub struct DialogWatch {
    dialog: PaneDialogWatch,
    scan: Option<Timer>,
    input: Option<Timer>,
}

impl DialogWatch {
    pub fn footer(&self) -> Option<&[u16]> {
        self.dialog.footer()
    }
    pub fn schedule_scan(&mut self) -> Option<ScheduledDialog> {
        self.schedule(DialogWake::Scan)
    }
    pub fn schedule_after_input(&mut self) -> Option<ScheduledDialog> {
        self.schedule(DialogWake::AfterInput)
    }

    pub fn poll(&mut self, id: u32, working: bool) -> Option<DialogPoll> {
        let wake = self.dialog.take_timer(id)?;
        let next = match wake {
            DialogWake::Scan => {
                self.scan = None;
                self.schedule_scan()
            }
            DialogWake::AfterInput => {
                self.input = None;
                None
            }
        };
        let capture = if wake.should_read(working) {
            self.dialog.begin_capture()
        } else {
            None
        };
        Some(DialogPoll { next, capture })
    }

    pub fn deadline(&self, id: u32) -> Option<Deadline> {
        [&self.scan, &self.input]
            .into_iter()
            .flatten()
            .find(|timer| timer.scheduled.id == id)
            .map(|timer| timer.scheduled.deadline.clone())
    }

    pub fn begin_capture(&mut self) -> Option<u32> {
        self.dialog.begin_capture()
    }
    pub fn complete_capture(&mut self, id: u32, screen: Option<&[u16]>, working: bool) -> bool {
        let text = screen.map(|units| decode(units, MAX_SCREEN_UNITS).unwrap_or_default());
        self.dialog.complete_capture(id, text.as_deref(), working)
    }
    pub fn note_working(&mut self) -> bool {
        self.dialog.note_working()
    }
    pub fn discard_capture(&mut self) {
        self.dialog.discard_capture();
        self.input = None;
    }
    pub fn stop(&mut self) {
        self.dialog.stop();
        self.scan = None;
        self.input = None;
    }

    pub fn release_unreceived(&mut self, timer: Option<u32>, capture: Option<u32>) {
        if let Some(id) = timer {
            self.dialog.cancel_timer(id);
            if self
                .scan
                .as_ref()
                .is_some_and(|timer| timer.scheduled.id == id)
            {
                self.scan = None;
            }
            if self
                .input
                .as_ref()
                .is_some_and(|timer| timer.scheduled.id == id)
            {
                self.input = None;
            }
        }
        if let Some(id) = capture {
            self.dialog.cancel_capture(id);
        }
    }

    fn schedule(&mut self, wake: DialogWake) -> Option<ScheduledDialog> {
        let id = self.dialog.arm(wake)?;
        let delay_ms = wake.delay_ms();
        let (cancel, deadline) = Deadline::start(Duration::from_millis(delay_ms));
        let scheduled = ScheduledDialog {
            id,
            delay_ms,
            deadline,
        };
        let timer = Some(Timer {
            scheduled: scheduled.clone(),
            _cancel: cancel,
        });
        match wake {
            DialogWake::Scan => self.scan = timer,
            DialogWake::AfterInput => self.input = timer,
        }
        Some(scheduled)
    }
}

#[cfg(test)]
mod tests;
