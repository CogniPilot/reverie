//! Select a replay suffix before copying text out of an immutable snapshot.
use super::{CLEAR_VIEWPORT, ControlPolicy, align_tail, filters};
use crate::terminal_buffer::{LINE_SEARCH_UNITS, TerminalBuffer};

#[derive(Clone, Copy)]
pub enum ReplayText<'a> {
    Units(&'a [u16]),
    Blocks(&'a TerminalBuffer),
}

impl ReplayText<'_> {
    pub(super) fn len(self) -> usize {
        match self {
            Self::Units(units) => units.len(),
            Self::Blocks(blocks) => blocks.len(),
        }
    }

    fn extend_tail(self, out: &mut Vec<u16>, units: usize) {
        match self {
            Self::Units(text) => out.extend_from_slice(&text[text.len() - units..]),
            Self::Blocks(blocks) => blocks.extend_tail(out, units),
        }
    }
}

pub(super) struct Chunks<'a> {
    parts: [ReplayText<'a>; 3],
    full_size: usize,
    retained: usize,
}

impl<'a> Chunks<'a> {
    pub(super) fn new(
        recording: ReplayText<'a>,
        capture: Option<ReplayText<'a>>,
        cap: usize,
    ) -> Self {
        let clear = if capture.is_some() && recording.len() != 0 {
            CLEAR_VIEWPORT
        } else {
            &[]
        };
        let parts = [
            recording,
            ReplayText::Units(clear),
            capture.unwrap_or(ReplayText::Units(&[])),
        ];
        let full_size = parts.into_iter().map(ReplayText::len).sum();
        let retained = if cap == 0 {
            full_size
        } else {
            cap.min(full_size)
        };
        Self {
            parts,
            full_size,
            retained,
        }
    }

    pub(super) fn full_size(&self) -> usize {
        self.full_size
    }

    pub(super) fn capped(&self) -> bool {
        self.full_size > self.retained
    }

    fn suffix(&self, count: usize) -> Vec<u16> {
        let mut buffer = Vec::with_capacity(count);
        let mut skip = self.full_size - count;
        for part in self.parts {
            let take = part.len().saturating_sub(skip);
            skip = skip.saturating_sub(part.len());
            if take != 0 {
                part.extend_tail(&mut buffer, take);
            }
        }
        buffer
    }

    pub(super) fn filtered(&self, tail: usize, redraws: bool, controls: ControlPolicy) -> Vec<u16> {
        // Probe with room for control removal. Never overlap the first line
        // the cap may discard. An inconclusive probe uses the entire retained
        // input, including the original banner and tail equality behavior.
        let width = tail.saturating_add((tail / 8).max(16 * 1024));
        let margin = if self.capped() { LINE_SEARCH_UNITS } else { 0 };
        if tail != 0 && width < self.retained.saturating_sub(margin) {
            let probe = self.prepare(width, redraws, controls);
            if probe.len() > tail && controls.independent_tail(&probe[..probe.len() - tail]) {
                return probe;
            }
        }
        self.prepare(self.retained, redraws, controls)
    }

    fn prepare(&self, width: usize, redraws: bool, controls: ControlPolicy) -> Vec<u16> {
        let partial = width < self.retained;
        let mut buffer = self.suffix(width);
        if !partial && self.capped() {
            align_tail(&mut buffer);
        }
        if redraws {
            filters::collapse_redraws(&mut buffer, partial);
        }
        controls.strip(&mut buffer);
        buffer
    }
}
