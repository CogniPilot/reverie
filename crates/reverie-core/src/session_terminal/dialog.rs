//! Dialog evidence and the pending screen reads of one session.
use crate::terminal_composer::admission::dialog_footer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DialogWake {
    Scan,
    AfterInput,
}

impl DialogWake {
    pub fn delay_ms(self) -> u64 {
        match self {
            Self::Scan => 30_000,
            Self::AfterInput => 1_000,
        }
    }

    pub fn should_read(self, working: bool) -> bool {
        self == Self::AfterInput || !working
    }
}

#[derive(Default)]
pub struct PaneDialogWatch {
    footer: Option<Vec<u16>>,
    sequence: u32,
    periodic: Option<u32>,
    after_input: Option<u32>,
    capture: Option<u32>,
}

impl PaneDialogWatch {
    pub fn footer(&self) -> Option<&[u16]> {
        self.footer.as_deref()
    }

    pub fn arm(&mut self, kind: DialogWake) -> Option<u32> {
        match kind {
            DialogWake::Scan if self.periodic.is_some() => return None,
            DialogWake::AfterInput if self.after_input.is_some() || self.footer.is_none() => {
                return None;
            }
            _ => {}
        }
        let id = self.next_id()?;
        match kind {
            DialogWake::Scan => self.periodic = Some(id),
            DialogWake::AfterInput => self.after_input = Some(id),
        }
        Some(id)
    }

    pub fn take_timer(&mut self, id: u32) -> Option<DialogWake> {
        if self.periodic == Some(id) {
            self.periodic = None;
            Some(DialogWake::Scan)
        } else if self.after_input == Some(id) {
            self.after_input = None;
            Some(DialogWake::AfterInput)
        } else {
            None
        }
    }

    pub fn begin_capture(&mut self) -> Option<u32> {
        let id = self.next_id()?;
        self.capture = Some(id);
        Some(id)
    }

    pub fn complete_capture(&mut self, id: u32, screen: Option<&str>, working: bool) -> bool {
        if self.capture != Some(id) {
            return false;
        }
        self.capture = None;
        self.observe(screen, working)
    }

    pub fn note_working(&mut self) -> bool {
        self.observe(None, true)
    }

    /// A running turn clears the dialog. An unreadable pane preserves its last evidence.
    fn observe(&mut self, screen: Option<&str>, working: bool) -> bool {
        let next = match (working, screen) {
            (true, _) => None,
            (false, Some(screen)) => dialog_footer(screen, None),
            (false, None) => return false,
        };
        self.capture = None;
        if self.footer == next {
            return false;
        }
        self.footer = next;
        true
    }

    pub fn discard_capture(&mut self) {
        self.capture = None;
        self.after_input = None;
    }

    pub fn cancel_capture(&mut self, id: u32) {
        if self.capture == Some(id) {
            self.capture = None;
        }
    }

    pub fn cancel_timer(&mut self, id: u32) {
        if self.periodic == Some(id) {
            self.periodic = None;
        }
        if self.after_input == Some(id) {
            self.after_input = None;
        }
    }

    pub fn stop(&mut self) {
        self.periodic = None;
        self.discard_capture();
    }

    fn next_id(&mut self) -> Option<u32> {
        self.sequence = self.sequence.checked_add(1)?;
        Some(self.sequence)
    }
}

#[cfg(test)]
mod tests;
