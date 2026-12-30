//! Shared terminal control filtering for live output and replay.
mod focus;

pub use focus::TerminalFocusFilter;

const ESC: u16 = 27;
const MAX_CSI_PREFIX: usize = 7;
const ALTERNATE_SCREEN: &[&[u8]] = &[b"47", b"1047", b"1049"];
// The first four modes track clicks. The rest select an encoding or alt-scroll.
const MOUSE: &[&[u8]] = &[
    b"1000", b"1001", b"1002", b"1003", b"1005", b"1006", b"1007",
];
const TRACKING_MODES: usize = 4;

/// Preserve a UTF-8 code point split across terminal reads. Invalid bytes and
/// an incomplete final code point use the ordinary UTF-8 replacement rules.
#[derive(Default)]
pub struct TerminalUtf8(Vec<u8>);

impl TerminalUtf8 {
    pub fn feed(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let incomplete = self.0.utf8_chunks().last().map_or(0, |chunk| {
            let bytes = chunk.invalid();
            if std::str::from_utf8(bytes).is_err_and(|error| error.error_len().is_none()) {
                bytes.len()
            } else {
                0
            }
        });
        let complete = self.0.len() - incomplete;
        let text = String::from_utf8_lossy(&self.0[..complete]).into_owned();
        self.0.drain(..complete);
        text
    }

    pub fn finish(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.0)).into_owned()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlPolicy {
    /// A direct PTY can pass the program's real alternate screen to the browser.
    Preserve,
    /// The tmux client has its own alternate-screen toggle. Keep the pane's clear and mouse controls.
    AlternateScreen,
    /// Keep scrollback erases. The Office publishes mouse tracking for synthetic taps.
    AlternateScreenAndMouse,
    /// Controlled full-screen CLIs repaint inside the browser's normal buffer.
    Full,
}

impl ControlPolicy {
    pub fn for_cli(alternate_screen: Option<&str>, uses_mux: bool) -> Self {
        match (alternate_screen, uses_mux) {
            (Some("strip-full"), _) => Self::Full,
            (Some("strip-mux-and-mouse"), true) => Self::AlternateScreenAndMouse,
            (_, true) => Self::AlternateScreen,
            _ => Self::Preserve,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::AlternateScreen => "alternate-screen",
            Self::AlternateScreenAndMouse => "alternate-screen-and-mouse",
            Self::Full => "full",
        }
    }

    pub(crate) fn strip(self, buffer: &mut Vec<u16>) {
        self.strip_with(buffer, |_, _| {});
    }

    /// No removable control contains a space or a line break. After all
    /// passes, either proves a partial control from earlier text cannot
    /// reach the following tail, even when stripping joins two fragments.
    pub(crate) fn independent_tail(self, prefix: &[u16]) -> bool {
        self == Self::Preserve || prefix.iter().any(|unit| matches!(*unit, 10 | 13 | 32))
    }

    fn strip_with(self, buffer: &mut Vec<u16>, tracking: impl FnMut(u8, bool)) {
        if self == Self::Preserve {
            return;
        }
        remove_matching(buffer, |rest| {
            dec_toggle(rest, ALTERNATE_SCREEN).map(|toggle| toggle.width)
        });
        if self == Self::Full {
            remove_matching(buffer, |rest| ascii_prefix(rest, b"\x1b[3J").then_some(4));
        }
        if matches!(self, Self::Full | Self::AlternateScreenAndMouse) {
            remove_mouse_controls(buffer, tracking);
        }
    }
}

fn remove_mouse_controls(buffer: &mut Vec<u16>, mut tracking: impl FnMut(u8, bool)) {
    remove_matching(buffer, |rest| {
        let toggle = dec_toggle(rest, MOUSE)?;
        if toggle.index < TRACKING_MODES {
            tracking(1 << toggle.index, toggle.enabled);
        }
        Some(toggle.width)
    });
}

/// Per-session carry for split controls and the tracking modes requested by its CLI.
#[derive(Default)]
pub struct LiveTerminalFilter {
    carry: Vec<u16>,
    tracking: u8,
}

#[derive(Debug, Eq, PartialEq)]
pub enum LiveTerminalOutput {
    Original,
    Deferred,
    Filtered {
        text: Vec<u16>,
        mouse_tracking_changes: Vec<bool>,
    },
}

impl LiveTerminalFilter {
    pub fn mouse_tracking(&self) -> bool {
        self.tracking != 0
    }

    /// A partial control belongs to its byte stream. Mouse tracking belongs to the pane.
    pub fn discard_partial(&mut self) {
        self.carry.clear();
    }

    pub fn reset(&mut self) -> bool {
        self.discard_partial();
        std::mem::take(&mut self.tracking) != 0
    }

    pub fn feed(&mut self, text: &[u16], policy: ControlPolicy) -> LiveTerminalOutput {
        if policy == ControlPolicy::Preserve || (self.carry.is_empty() && !text.contains(&ESC)) {
            return LiveTerminalOutput::Original;
        }
        let mut buffer = std::mem::take(&mut self.carry);
        buffer.extend_from_slice(text);
        if let Some(start) = unfinished_csi(&buffer) {
            self.carry.extend_from_slice(&buffer[start..]);
            buffer.truncate(start);
            if buffer.is_empty() {
                return LiveTerminalOutput::Deferred;
            }
        }
        let mut changes = Vec::new();
        policy.strip_with(&mut buffer, |mode, enabled| {
            let before = self.mouse_tracking();
            if enabled {
                self.tracking |= mode;
            } else {
                self.tracking &= !mode;
            }
            let after = self.mouse_tracking();
            if before != after {
                changes.push(after);
            }
        });
        LiveTerminalOutput::Filtered {
            text: buffer,
            mouse_tracking_changes: changes,
        }
    }
}

fn unfinished_csi(text: &[u16]) -> Option<usize> {
    let start = text.len().saturating_sub(MAX_CSI_PREFIX);
    let escape = start + text[start..].iter().rposition(|unit| *unit == ESC)?;
    match &text[escape + 1..] {
        [] => Some(escape),
        [91, tail @ ..] => {
            let digits = tail.strip_prefix(&[63]).unwrap_or(tail);
            (digits.len() <= 4 && digits.iter().all(|unit| matches!(unit, 48..=57)))
                .then_some(escape)
        }
        _ => None,
    }
}

pub(crate) fn ascii_prefix<Unit: Copy + Eq + From<u8>>(text: &[Unit], ascii: &[u8]) -> bool {
    text.get(..ascii.len()).is_some_and(|prefix| {
        prefix
            .iter()
            .copied()
            .eq(ascii.iter().copied().map(Unit::from))
    })
}

struct DecToggle {
    index: usize,
    width: usize,
    enabled: bool,
}

fn dec_toggle(text: &[u16], modes: &[&[u8]]) -> Option<DecToggle> {
    if !ascii_prefix(text, b"\x1b[?") {
        return None;
    }
    let parameters = &text[3..];
    let (index, mode) = modes
        .iter()
        .enumerate()
        .find(|(_, mode)| ascii_prefix(parameters, mode))?;
    let ending = parameters.get(mode.len())?;
    matches!(*ending, 104 | 108).then_some(DecToggle {
        index,
        width: 4 + mode.len(),
        enabled: *ending == u16::from(b'h'),
    })
}

fn remove_matching<Unit: Copy + Eq + From<u8>>(
    buffer: &mut Vec<Unit>,
    mut match_control: impl FnMut(&[Unit]) -> Option<usize>,
) {
    let mut gaps = 0;
    let mut offset = 0;
    while let Some(index) = buffer[offset..]
        .iter()
        .position(|unit| *unit == Unit::from(b'\x1b'))
    {
        let position = index + offset;
        let (end, width) =
            match_control(&buffer[position..]).map_or((position + 1, 0), |width| (position, width));
        if gaps != 0 {
            buffer.copy_within(offset..end, offset - gaps);
        }
        offset = end + width;
        gaps += width;
    }
    if gaps != 0 {
        buffer.copy_within(offset.., offset - gaps);
        buffer.truncate(buffer.len() - gaps);
    }
}

#[cfg(test)]
mod tests;
