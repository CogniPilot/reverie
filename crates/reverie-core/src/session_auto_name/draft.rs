use super::{high_surrogate, low_surrogate, points};
use crate::chat_message::{trim, whitespace};

const MAX_DRAFT_POINTS: usize = 8_192;

#[derive(Default)]
pub(super) struct Draft {
    units: Vec<u16>,
    count: usize,
    overflow: usize,
    tainted: bool,
}

impl Draft {
    pub(super) fn append(&mut self, point: &[u16]) {
        if self.overflow > 0 {
            self.overflow = self.overflow.saturating_add(1);
            return;
        }
        if let [low] = point
            && low_surrogate(*low)
            && self.units.last().is_some_and(|&unit| high_surrogate(unit))
        {
            self.units.push(*low);
        } else if self.count < MAX_DRAFT_POINTS {
            self.units.extend_from_slice(point);
            self.count += 1;
        } else {
            self.overflow = 1;
        }
    }

    pub(super) fn separator(&mut self) {
        if self.overflow == 0 && self.units.last().is_some_and(|&unit| !whitespace(unit)) {
            self.append(&[0x20]);
        }
    }

    pub(super) fn backspace(&mut self) {
        if self.overflow > 0 {
            self.overflow -= 1;
        } else if let Some(last) = self.units.pop() {
            if low_surrogate(last) && self.units.last().is_some_and(|&unit| high_surrogate(unit)) {
                self.units.pop();
            }
            self.count -= 1;
        }
    }

    pub(super) fn kill_word(&mut self) {
        self.overflow = 0;
        let Some(last) = self.units.iter().rposition(|&unit| !whitespace(unit)) else {
            return;
        };
        let keep = self.units[..last]
            .iter()
            .rposition(|&unit| whitespace(unit))
            .map_or(0, |position| position + 1);
        self.units.truncate(keep);
        self.count = points(&self.units).count();
    }

    pub(super) fn taint(&mut self) {
        self.tainted = true;
    }

    pub(super) fn take_submitted(&mut self) -> Option<Vec<u16>> {
        let draft = std::mem::take(self);
        let prompt = trim(&draft.units);
        (!draft.tainted && !prompt.is_empty()).then(|| prompt.to_vec())
    }
}
