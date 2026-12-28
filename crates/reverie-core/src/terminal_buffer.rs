//! Bounded terminal recording measured in UTF-16 code units.
use crate::chat_message::whitespace;
use std::{collections::VecDeque, iter::Peekable, sync::Arc};

const BLOCK_UNITS: usize = 4096;
pub(crate) const LINE_SEARCH_UNITS: usize = 4096;

/// Batches small writes into blocks and retains the suffix across trims.
#[derive(Clone)]
pub struct TerminalBuffer {
    blocks: VecDeque<Block>,
    len: usize,
    max: usize,
    trim_to: usize,
}

impl TerminalBuffer {
    pub fn new(max: usize, trim_to: usize) -> Self {
        let max = max.max(1);
        Self {
            blocks: VecDeque::new(),
            len: 0,
            max,
            trim_to: trim_to.clamp(1, max),
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.blocks.clear();
        self.len = 0;
    }

    pub fn replace(&mut self, text: &[u16]) {
        self.clear();
        self.append(text);
    }

    /// Trim the startup prefix only after the Claude composer is visible.
    /// Keep the retained suffix in its original blocks, including every UTF-16 unit.
    pub fn trim_claude_startup(&mut self) -> bool {
        if !self
            .blocks
            .iter()
            .flat_map(Block::iter)
            .any(|unit| unit == 0x276f)
        {
            return false;
        }
        let remove = startup_prefix(self.blocks.iter().flat_map(Block::iter));
        self.discard(remove);
        true
    }

    pub fn append(&mut self, text: &[u16]) {
        if text.is_empty() {
            return;
        }
        let trim = text.len() > self.max - self.len;
        if !trim {
            self.append_blocks(text);
            return;
        }
        // Skip text the trim would immediately discard, even on an oversized write.
        let keep_old = self.trim_to.saturating_sub(text.len());
        self.discard(self.len - keep_old);
        let keep_new = self.trim_to.min(text.len());
        self.append_blocks(&text[text.len() - keep_new..]);
        let prefix = line_boundary_discard(self.blocks.iter().flat_map(Block::iter));
        self.discard(prefix);
    }

    /// Copy only the requested suffix. Older blocks' text is never joined.
    pub fn tail(&self, limit: usize) -> Vec<u16> {
        let mut result = Vec::with_capacity(limit.min(self.len));
        self.extend_tail(&mut result, limit);
        result
    }

    pub(crate) fn extend_tail(&self, result: &mut Vec<u16>, limit: usize) {
        let take = limit.min(self.len);
        if take == 0 {
            return;
        }
        let mut first_take = take;
        let mut blocks = self.blocks.iter();
        for block in blocks.by_ref().rev() {
            if block.len() >= first_take {
                break;
            }
            first_take -= block.len();
        }
        let skip = blocks.len();
        if let Some(first) = self.blocks.get(skip) {
            first.extend_tail(result, first_take);
        }
        for block in self.blocks.iter().skip(skip + 1) {
            block.extend_tail(result, block.len());
        }
    }

    /// Copy a bounded window of the retained recording.
    pub fn slice(&self, offset: usize, limit: usize) -> Vec<u16> {
        let mut left = limit.min(self.len.saturating_sub(offset));
        let mut result = Vec::with_capacity(left);
        let first = self.blocks.front().map_or(0, Block::len);
        // Every block between the trimmed first block and the last block is full.
        let (skip, mut offset) = if offset < first {
            (0, offset)
        } else {
            let rest = offset - first;
            (1 + rest / BLOCK_UNITS, rest % BLOCK_UNITS)
        };
        for block in self.blocks.iter().skip(skip) {
            if left == 0 {
                break;
            }
            let count = left.min(block.len() - offset);
            block.extend_range(&mut result, offset, count);
            left -= count;
            offset = 0;
        }
        result
    }

    fn append_blocks(&mut self, mut text: &[u16]) {
        self.len += text.len();
        if let Some(last) = self.blocks.back_mut() {
            let added = last.append(text);
            text = &text[added..];
        }
        for part in text.chunks(BLOCK_UNITS) {
            self.blocks.push_back(Block::new(part));
        }
    }

    fn discard(&mut self, mut count: usize) {
        self.len -= count;
        while count > 0 {
            let block = self.blocks.front_mut().expect("bounded discard has data");
            if count < block.len() {
                block.start += count;
                break;
            }
            count -= block.len();
            self.blocks.pop_front();
        }
    }
}

fn startup_prefix(units: impl Iterator<Item = u16>) -> usize {
    let mut units = units.peekable();
    let mut length = 0;
    while let Some(unit) = units.next() {
        if whitespace(unit) {
            length += 1;
        } else if unit == 0x1b
            && let Some(width) = startup_csi(&mut units)
        {
            length += width;
        } else {
            break;
        }
    }
    length
}

fn startup_csi(units: &mut Peekable<impl Iterator<Item = u16>>) -> Option<usize> {
    if units.next()? != u16::from(b'[') {
        return None;
    }
    let mut width = 2 + usize::from(units.next_if_eq(&u16::from(b'?')).is_some());
    while units
        .next_if(|unit| matches!(*unit, 0x30..=0x39 | 0x3b))
        .is_some()
    {
        width += 1;
    }
    u8::try_from(units.next()?)
        .ok()?
        .is_ascii_alphabetic()
        .then_some(width + 1)
}

#[derive(Clone)]
struct Block {
    start: usize,
    units: Arc<Units>,
}

// The common ASCII and Latin-1 path uses one byte per code unit. Widening
// copies a single block and preserves split or unpaired UTF-16 surrogates.
#[derive(Clone)]
enum Units {
    Compact(Vec<u8>),
    Wide(Vec<u16>),
}

impl Block {
    fn new(text: &[u16]) -> Self {
        let units = if compact(text) {
            let mut units = Vec::with_capacity(BLOCK_UNITS);
            units.extend(text.iter().map(|unit| *unit as u8));
            Units::Compact(units)
        } else {
            let mut units = Vec::with_capacity(BLOCK_UNITS);
            units.extend_from_slice(text);
            Units::Wide(units)
        };
        Self {
            start: 0,
            units: Arc::new(units),
        }
    }

    fn end(&self) -> usize {
        match self.units.as_ref() {
            Units::Compact(text) => text.len(),
            Units::Wide(text) => text.len(),
        }
    }

    fn len(&self) -> usize {
        self.end() - self.start
    }

    fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        (self.start..self.end()).map(|index| match self.units.as_ref() {
            Units::Compact(text) => u16::from(text[index]),
            Units::Wide(text) => text[index],
        })
    }

    fn extend_tail(&self, output: &mut Vec<u16>, count: usize) {
        self.extend_range(output, self.len() - count, count);
    }

    fn extend_range(&self, output: &mut Vec<u16>, offset: usize, count: usize) {
        let start = self.start + offset;
        let end = start + count;
        match self.units.as_ref() {
            Units::Compact(text) => output.extend(text[start..end].iter().copied().map(u16::from)),
            Units::Wide(text) => output.extend_from_slice(&text[start..end]),
        }
    }

    fn append(&mut self, text: &[u16]) -> usize {
        let count = text.len().min(BLOCK_UNITS - self.end());
        if count == 0 {
            return 0;
        }
        let text = &text[..count];
        let units = Arc::make_mut(&mut self.units);
        match units {
            Units::Compact(block) if compact(text) => {
                block.extend(text.iter().map(|unit| *unit as u8))
            }
            Units::Compact(block) => {
                let mut wide = Vec::with_capacity(BLOCK_UNITS);
                wide.extend(block.iter().copied().map(u16::from));
                wide.extend_from_slice(text);
                *units = Units::Wide(wide);
            }
            Units::Wide(block) => block.extend_from_slice(text),
        }
        count
    }
}

fn compact(text: &[u16]) -> bool {
    text.iter().all(|unit| *unit <= u16::from(u8::MAX))
}

/// Skip a partial first line after truncating raw terminal data.
pub(crate) fn line_boundary_discard(units: impl Iterator<Item = u16>) -> usize {
    units
        .take(LINE_SEARCH_UNITS)
        .position(|unit| unit == u16::from(b'\n'))
        .filter(|offset| *offset != 0)
        .map_or(0, |offset| offset + 1)
}

#[cfg(test)]
mod tests;
