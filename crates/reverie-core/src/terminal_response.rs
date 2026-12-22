//! Select and prepare the response for a terminal history read.
use crate::chat_message::whitespace;
use crate::terminal_buffer::line_boundary_discard;

mod filters;
pub use crate::terminal_control::ControlPolicy;

const CLEAR_VIEWPORT: &[u16] = &[27, 91, 72, 27, 91, 50, 74];

#[derive(Clone, Copy)]
pub struct ReplayRequest {
    lines: Option<u32>,
    history_limit: u32,
    max_units: usize,
    tail: usize,
    prefer_recording: bool,
}

pub struct ReplayCapture<'a> {
    pub text: &'a [u16],
    pub size: Option<(u32, u32)>,
    pub history_lines: Option<u32>,
}

pub struct ReplayInput<'a> {
    pub recording: &'a [u16],
    pub capture: Option<ReplayCapture<'a>>,
    pub remote: bool,
    pub controls: ControlPolicy,
    pub collapse_redraws: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplaySource {
    History,
    Visible,
    FullHistory,
}

impl ReplaySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::History => "history",
            Self::Visible => "mux-visible",
            Self::FullHistory => "mux-full-history",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Truncation {
    Tail,
    Capped,
}

impl Truncation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tail => "tail",
            Self::Capped => "capped",
        }
    }
}

pub struct ReplayResponse {
    pub buffer: Vec<u16>,
    pub source: ReplaySource,
    pub full_size: usize,
    pub truncation: Option<Truncation>,
    pub history_lines_cut: bool,
    pub capture_size: Option<(u32, u32)>,
    pub pane_history_lines: Option<u32>,
}

impl ReplayRequest {
    pub fn new(
        full: Option<&str>,
        lines: Option<&str>,
        tail: Option<&[u16]>,
        alt: Option<&str>,
        history_limit: u32,
        max_units: usize,
    ) -> Self {
        let full = matches!(full, Some("1" | "true"));
        Self {
            lines: full.then(|| bounded_lines(lines, history_limit)),
            history_limit,
            max_units,
            tail: tail.map_or(0, positive_decimal_prefix),
            prefer_recording: alt == Some("recording"),
        }
    }

    pub fn history_lines(&self) -> Option<u32> {
        self.lines
    }

    pub fn uses_recording(&self, pane_has_output: bool) -> bool {
        !pane_has_output || self.lines.is_none()
    }

    /// An alternate-screen pane holds one screen. The recording can carry older
    /// output, except when a separate remote capture already supplies it.
    pub fn switch_to_recording(&mut self, alternate_on: bool, remote_history: bool) -> bool {
        if self.prefer_recording && alternate_on && !remote_history {
            return self.lines.take().is_some();
        }
        false
    }

    pub fn compose(&self, input: ReplayInput<'_>) -> ReplayResponse {
        let capture = input.capture.filter(|capture| !capture.text.is_empty());
        let source = match (&capture, self.lines) {
            (None, _) => ReplaySource::History,
            (Some(_), None) => ReplaySource::Visible,
            (Some(_), Some(_)) => ReplaySource::FullHistory,
        };
        let full = source == ReplaySource::FullHistory;
        let history_lines = capture.as_ref().and_then(|frame| frame.history_lines);
        let history_lines_cut = full
            && self
                .lines
                .zip(history_lines)
                .is_some_and(|(limit, available)| limit < self.history_limit && available > limit);
        let recording = if self.uses_recording(capture.is_some()) {
            input.recording
        } else {
            &[]
        };
        let chunks = replay_chunks(recording, capture.as_ref());
        let full_size = chunks.iter().map(|part| part.len()).sum::<usize>();
        let after_cap = if self.max_units == 0 {
            full_size
        } else {
            full_size.min(self.max_units)
        };
        let mut buffer: Vec<_> = chunks
            .into_iter()
            .flatten()
            .copied()
            .skip(full_size - after_cap)
            .collect();
        let mut truncation = history_lines_cut.then_some(Truncation::Tail);
        if after_cap < full_size {
            align_tail(&mut buffer);
            truncation = Some(Truncation::Capped);
        }
        if !full && input.collapse_redraws {
            filters::collapse_redraws(&mut buffer);
        }
        input.controls.strip(&mut buffer);
        if self.tail > 0 && self.tail < buffer.len() {
            let prefix = buffer.len() - self.tail;
            discard_prefix(&mut buffer, prefix);
            align_tail(&mut buffer);
            truncation.get_or_insert(Truncation::Tail);
        } else if !full {
            filters::skip_to_banner(&mut buffer);
        }
        buffer.retain(|unit| *unit != 12);
        if !full {
            let leading_spaces = buffer.iter().take_while(|unit| whitespace(**unit)).count();
            discard_prefix(&mut buffer, leading_spaces);
        }
        ReplayResponse {
            buffer,
            source,
            full_size,
            truncation,
            history_lines_cut,
            capture_size: capture.and_then(|frame| frame.size),
            pane_history_lines: history_lines.filter(|_| !input.remote),
        }
    }
}

fn replay_chunks<'a>(recording: &'a [u16], capture: Option<&ReplayCapture<'a>>) -> [&'a [u16]; 3] {
    match capture {
        Some(capture) if recording.is_empty() => [capture.text, &[], &[]],
        Some(capture) => [recording, CLEAR_VIEWPORT, capture.text],
        None => [recording, &[], &[]],
    }
}

fn discard_prefix(buffer: &mut Vec<u16>, units: usize) {
    if units != 0 {
        buffer.drain(..units);
    }
}

fn align_tail(buffer: &mut Vec<u16>) {
    let prefix = line_boundary_discard(buffer.iter().copied());
    discard_prefix(buffer, prefix);
}

fn bounded_lines(lines: Option<&str>, ceiling: u32) -> u32 {
    lines
        .filter(|raw| (1..=9).contains(&raw.len()) && raw.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|raw| raw.parse::<u32>().ok())
        .filter(|lines| *lines != 0)
        .map_or(ceiling, |lines| lines.min(ceiling))
}

fn positive_decimal_prefix(raw: &[u16]) -> usize {
    let raw = &raw[raw.iter().take_while(|unit| whitespace(**unit)).count()..];
    let raw = raw.strip_prefix(&[u16::from(b'+')]).unwrap_or(raw);
    raw.iter()
        .copied()
        .take_while(|unit| matches!(unit, 48..=57))
        .fold(0usize, |value, unit| {
            value
                .saturating_mul(10)
                .saturating_add(usize::from(unit - 48))
        })
}

#[cfg(test)]
mod tests;
