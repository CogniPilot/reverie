use super::{MAX_OUTPUT_UNITS, OutputDeadline, PendingFlush};

const FLUSH_MS: u64 = 100;
const NEWLINE: u16 = 0x0a;

#[derive(Default)]
pub struct PromptBatch {
    pub lines: Vec<Vec<u16>>,
    pub overflow: Option<Vec<u16>>,
    pub deadline: Option<OutputDeadline>,
}

#[derive(Default)]
pub struct PromptOutput {
    partial: Vec<u16>,
    deadline: PendingFlush,
}

impl PromptOutput {
    pub fn push(&mut self, data: &[u16]) -> PromptBatch {
        self.partial.extend_from_slice(data);
        if self.partial.len() > MAX_OUTPUT_UNITS {
            self.deadline.cancel();
            let mut overflow = std::mem::take(&mut self.partial);
            overflow.push(NEWLINE);
            return PromptBatch {
                overflow: Some(overflow),
                ..PromptBatch::default()
            };
        }
        let lines = self.complete_lines();
        let deadline = if self.partial.is_empty() {
            self.deadline.cancel();
            None
        } else {
            self.deadline.arm(FLUSH_MS)
        };
        PromptBatch {
            lines,
            overflow: None,
            deadline,
        }
    }

    pub fn pending(&self) -> bool {
        self.deadline.current.is_some()
    }

    pub fn elapsed(&mut self, id: u32) -> Option<Vec<u16>> {
        self.deadline
            .take(id)
            .then(|| std::mem::take(&mut self.partial))
    }

    /// Retire the deadline and return the final unterminated text of this run.
    pub fn finish(&mut self) -> Option<Vec<u16>> {
        self.deadline.cancel();
        (!self.partial.is_empty()).then(|| std::mem::take(&mut self.partial))
    }

    fn complete_lines(&mut self) -> Vec<Vec<u16>> {
        let Some(last) = self.partial.iter().rposition(|&unit| unit == NEWLINE) else {
            return Vec::new();
        };
        let tail = self.partial.split_off(last + 1);
        let data = std::mem::replace(&mut self.partial, tail);
        data[..last]
            .split(|&unit| unit == NEWLINE)
            .map(<[u16]>::to_vec)
            .collect()
    }
}

#[cfg(test)]
mod tests;
