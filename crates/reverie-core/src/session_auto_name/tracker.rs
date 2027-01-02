use super::{draft::Draft, points};

const ESC: u16 = 0x1b;
const MAX_SEQUENCE_UNITS: usize = 64;

/// A best-effort composer transcript. History and unknowable edits taint the
/// draft so a subsequent Enter cannot report an unrelated fragment.
#[derive(Default)]
pub struct SubmittedPromptTracker {
    draft: Draft,
    sequence: Vec<u16>,
    in_paste: bool,
}

impl SubmittedPromptTracker {
    /// A missing input write makes the current composer unknowable until its
    /// next submission or explicit clear. Never report its remaining fragment.
    pub fn missed_input(&mut self) {
        self.sequence.clear();
        self.in_paste = false;
        self.draft.taint();
    }

    pub fn feed(&mut self, units: &[u16]) -> Vec<Vec<u16>> {
        let mut submitted = Vec::new();
        for point in points(units) {
            if !self.sequence.is_empty() {
                self.continue_sequence(point);
            } else if point == [ESC] {
                self.sequence.push(ESC);
            } else {
                submitted.extend(self.handle_key(point));
            }
        }
        // A lone Esc write is an interrupt key. The terminal sends the entire
        // Alt chord in one write, so the next write starts with a fresh key.
        if self.sequence == [ESC] {
            self.sequence.clear();
        }
        submitted
    }

    fn continue_sequence(&mut self, point: &[u16]) {
        if self.sequence == [ESC] {
            self.begin_sequence(point);
            return;
        }
        self.sequence.extend_from_slice(point);
        if self.sequence.len() > MAX_SEQUENCE_UNITS {
            self.sequence.clear();
            self.draft.taint();
            return;
        }
        match self.sequence[1] {
            0x5b => self.continue_csi(point),
            0x4f => {
                self.sequence.clear();
                if is_history_key(point) {
                    self.draft.taint();
                }
            }
            // OSC and DCS terminate at BEL or ST.
            _ if point == [0x07] || self.sequence.ends_with(&[ESC, 0x5c]) => {
                self.sequence.clear();
            }
            _ => {}
        }
    }

    fn begin_sequence(&mut self, point: &[u16]) {
        match point {
            [0x5b | 0x4f | 0x5d | 0x50] => self.sequence.extend_from_slice(point),
            [ESC] => {}
            [0x0a | 0x0d] => {
                self.sequence.clear();
                self.draft.separator();
            }
            _ => self.sequence.clear(),
        }
    }

    fn continue_csi(&mut self, point: &[u16]) {
        match point {
            [0x40..=0x7e] => {
                self.finish_csi(point);
                self.sequence.clear();
            }
            [0x20..=0x3f] => {}
            [ESC] => {
                self.sequence.clear();
                self.sequence.push(ESC);
            }
            _ => {
                self.sequence.clear();
                // A stray Enter inside malformed input clears the draft.
                // It does not report a submitted prompt.
                drop(self.handle_key(point));
            }
        }
    }

    fn finish_csi(&mut self, point: &[u16]) {
        match self.sequence.as_slice() {
            [ESC, 0x5b, 0x32, 0x30, 0x30, 0x7e] => self.in_paste = true,
            [ESC, 0x5b, 0x32, 0x30, 0x31, 0x7e] => self.in_paste = false,
            _ if is_history_key(point) => self.draft.taint(),
            _ => {}
        }
    }

    fn handle_key(&mut self, point: &[u16]) -> Option<Vec<u16>> {
        if self.in_paste {
            if matches!(point, [0x00..=0x1f | 0x7f]) {
                self.draft.separator();
            } else {
                self.draft.append(point);
            }
            return None;
        }
        match point {
            [0x0d] => return self.draft.take_submitted(),
            [0x0a] => self.draft.separator(),
            [0x08 | 0x7f] => self.draft.backspace(),
            [0x17] => self.draft.kill_word(),
            [0x03 | 0x15] => self.draft = Draft::default(),
            [0x0e | 0x10 | 0x12 | 0x1f] => self.draft.taint(),
            [0x00..=0x1f] => {}
            _ => self.draft.append(point),
        }
        None
    }
}

fn is_history_key(point: &[u16]) -> bool {
    matches!(point, [0x41 | 0x42])
}
