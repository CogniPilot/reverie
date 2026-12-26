//! Match terminal output in UTF-16, including boundaries between chunks.
use crate::chat_message::{lowercase, trim};
use std::borrow::Cow;

const ESC: u16 = 0x1b;
const BEL: u16 = 7;
const CONTEXT: usize = 80;
const MAX_PENDING_ESCAPE: usize = 512;

#[derive(Default)]
pub(super) struct Stream {
    pending: Vec<u16>,
}

impl Stream {
    pub(super) fn observe(&mut self, chunk: &[u16]) -> Vec<u16> {
        let raw = if self.pending.is_empty() {
            Cow::Borrowed(chunk)
        } else {
            let mut raw = std::mem::take(&mut self.pending);
            raw.extend_from_slice(chunk);
            Cow::Owned(raw)
        };
        let end = raw.iter().rposition(|&unit| unit == ESC).filter(|&start| {
            raw.len() - start <= MAX_PENDING_ESCAPE && incomplete(&raw[start + 1..])
        });
        let end = end.unwrap_or(raw.len());
        self.pending.extend_from_slice(&raw[end..]);
        normalize(&raw[..end])
    }
}

pub fn normalize(raw: &[u16]) -> Vec<u16> {
    if !raw.contains(&ESC) {
        return raw.to_vec();
    }
    strip(&strip(raw, full_escape), residual_escape)
}

/// Strip complete presentation controls. A partial or unknown control means the
/// capture cannot prove what is visible in a composer.
pub(crate) fn confirmed_text(raw: &[u16]) -> Option<Cow<'_, [u16]>> {
    let Some(escape) = raw.iter().position(|&unit| unit == ESC) else {
        return Some(Cow::Borrowed(raw));
    };
    let mut text = Vec::with_capacity(raw.len());
    let mut rest = raw;
    let mut position = escape;
    loop {
        text.extend_from_slice(&rest[..position]);
        let control = &rest[position + 1..];
        rest = &control[complete_escape(control)?..];
        let Some(next) = rest.iter().position(|&unit| unit == ESC) else {
            text.extend_from_slice(rest);
            return Some(Cow::Owned(text));
        };
        position = next;
    }
}

fn complete_escape(after: &[u16]) -> Option<usize> {
    match after {
        [0x5b, tail @ ..] => complete_csi(tail).map(|length| length + 1),
        [0x5d | 0x50 | 0x58 | 0x5e | 0x5f, tail @ ..] => {
            string_escape(tail).map(|length| length + 1)
        }
        _ => residual_escape(after),
    }
}

fn complete_csi(tail: &[u16]) -> Option<usize> {
    let parameters = tail
        .iter()
        .take_while(|&&unit| (0x30..=0x3f).contains(&unit))
        .count();
    let final_byte = parameters
        + tail[parameters..]
            .iter()
            .take_while(|&&unit| intermediate(unit))
            .count();
    matches!(tail.get(final_byte), Some(0x40..=0x7e)).then_some(final_byte + 1)
}

fn strip(raw: &[u16], escape: fn(&[u16]) -> Option<usize>) -> Vec<u16> {
    let mut text = Vec::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(offset) = rest.iter().position(|&unit| unit == ESC) {
        let after = &rest[offset + 1..];
        if let Some(skip) = escape(after) {
            text.extend_from_slice(&rest[..offset]);
            rest = &after[skip..];
        } else {
            text.extend_from_slice(&rest[..=offset]);
            rest = after;
        }
    }
    text.extend_from_slice(rest);
    text
}

fn full_escape(after: &[u16]) -> Option<usize> {
    let (&first, tail) = after.split_first()?;
    match first {
        0x5b => {
            let end = tail.iter().position(|&unit| !parameter(unit))?;
            matches!(tail[end], 0x41..=0x5a | 0x61..=0x7a).then_some(end + 2)
        }
        0x5d => string_escape(tail).map(|len| len + 1),
        0x3d | 0x3e => Some(1),
        _ => None,
    }
}

fn residual_escape(after: &[u16]) -> Option<usize> {
    if let Some((&first, tail)) = after.split_first()
        && matches!(first, 0x50 | 0x58 | 0x5e | 0x5f)
        && let Some(len) = string_escape(tail)
    {
        return Some(len + 1);
    }
    let end = after.iter().position(|&unit| !intermediate(unit))?;
    matches!(after[end], 0x30..=0x7e).then_some(end + 1)
}

fn string_escape(tail: &[u16]) -> Option<usize> {
    let end = tail.iter().position(|&unit| matches!(unit, BEL | ESC))?;
    match &tail[end..] {
        [BEL, ..] => Some(end + 1),
        [ESC, 0x5c, ..] => Some(end + 2),
        _ => None,
    }
}

fn incomplete(after: &[u16]) -> bool {
    match after {
        [0x5b, tail @ ..] => tail.iter().copied().all(parameter),
        [0x5d | 0x50 | 0x58 | 0x5e | 0x5f, tail @ ..] => {
            !tail.iter().any(|&unit| matches!(unit, BEL | ESC))
        }
        tail => tail.iter().copied().all(intermediate),
    }
}

fn parameter(unit: u16) -> bool {
    matches!(unit, 0x30..=0x39 | 0x3b | 0x3f)
}

fn intermediate(unit: u16) -> bool {
    matches!(unit, 0x20..=0x2f)
}

pub(super) struct OutputMatch {
    needle: Vec<u16>,
    fallback: Vec<usize>,
    nocase: bool,
    carry: Vec<u16>,
}

impl OutputMatch {
    pub(super) fn new(needle: Vec<u16>, nocase: bool) -> Self {
        let needle = if nocase { lowercase(&needle) } else { needle };
        let mut fallback = vec![0; needle.len()];
        let mut length = 0;
        for (index, &unit) in needle.iter().enumerate().skip(1) {
            length = advance(unit, length, &needle, &fallback);
            fallback[index] = length;
        }
        Self {
            needle,
            fallback,
            nocase,
            carry: Vec::new(),
        }
    }

    pub(super) fn observe(&mut self, text: &[u16]) -> Option<Vec<u16>> {
        let mut haystack = std::mem::take(&mut self.carry);
        haystack.extend_from_slice(text);
        let comparison = if self.nocase {
            Cow::Owned(lowercase(&haystack))
        } else {
            Cow::Borrowed(haystack.as_slice())
        };
        if let Some(start) = self.find(&comparison) {
            let end = start + self.needle.len();
            return Some(snippet(&haystack, &comparison, start, end));
        }
        let keep = self.needle.len().saturating_sub(1).max(CONTEXT);
        self.carry
            .extend_from_slice(&haystack[haystack.len().saturating_sub(keep)..]);
        None
    }

    fn find(&self, haystack: &[u16]) -> Option<usize> {
        if self.needle.is_empty() {
            return Some(0);
        }
        let mut length = 0;
        for (index, &unit) in haystack.iter().enumerate() {
            length = advance(unit, length, &self.needle, &self.fallback);
            if length == self.needle.len() {
                return Some(index + 1 - length);
            }
        }
        None
    }
}

fn advance(unit: u16, mut length: usize, needle: &[u16], fallback: &[usize]) -> usize {
    while length > 0 && needle[length] != unit {
        length = fallback[length - 1];
    }
    length + usize::from(needle[length] == unit)
}

fn snippet(raw: &[u16], comparison: &[u16], start: usize, end: usize) -> Vec<u16> {
    let drift = comparison.len().saturating_sub(raw.len());
    let start = original_index(raw, start, drift).saturating_sub(CONTEXT);
    let end = (original_index(raw, end, drift) + CONTEXT).min(raw.len());
    let mut result = Vec::with_capacity(end - start);
    let mut line_breaks = 0;
    for &unit in &raw[start..end] {
        match unit {
            0..=8 | 11 | 12 | 14..=31 | 127..=159 => {}
            10 | 13 => append_break(&mut result, &mut line_breaks, unit),
            _ => {
                line_breaks = 0;
                result.push(unit);
            }
        }
    }
    trim(&result).to_vec()
}

fn append_break(text: &mut Vec<u16>, run: &mut usize, unit: u16) {
    match *run {
        0 => text.push(unit),
        1 => {
            text.pop();
            text.push(10);
        }
        _ => return,
    }
    *run += 1;
}

fn original_index(raw: &[u16], index: usize, drift: usize) -> usize {
    let (mut low, mut high) = (index.saturating_sub(drift), index.min(raw.len()));
    while low < high {
        let mid = (low + high).div_ceil(2);
        if lowercase(&raw[..mid]).len() <= index {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}
