//! Convert the attached tmux client's byte stream for display and activity.
use super::{
    super::{recordings::Recordings, waits::WaitLane},
    Scope,
};
use reverie_contracts::terminal_lane_v1::{
    AttachmentDisplayOptions, AttachmentOutput, AttachmentPolicy, RequestId, SessionId,
};
use reverie_core::terminal_control::{
    ControlPolicy, LiveTerminalFilter, LiveTerminalOutput, TerminalUtf8,
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const FOCUS: &[&str] = &["\x1b[?1004h", "\x1b[?1004l", "\x1b[I", "\x1b[O"];
const MAX_FOCUS_PREFIX: usize = 7;

pub(super) struct Projection {
    state: Mutex<(Display, AttachmentPolicy)>,
    recordings: Arc<Recordings>,
    recording: Option<RequestId>,
    waits: Arc<WaitLane>,
    session: Vec<u16>,
}

impl Projection {
    pub(super) fn records(&self, id: RequestId) -> bool {
        self.recording == Some(id)
    }

    pub(super) fn new(
        recordings: Arc<Recordings>,
        options: AttachmentDisplayOptions,
        waits: Arc<WaitLane>,
        session: &SessionId,
    ) -> Self {
        Self {
            state: Mutex::new((Display::default(), options.policy)),
            recordings,
            recording: options.recording,
            waits,
            session: session.as_str().encode_utf16().collect(),
        }
    }

    fn state(&self) -> MutexGuard<'_, (Display, AttachmentPolicy)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn policy(&self, policy: AttachmentPolicy) {
        self.state().1 = policy;
    }

    pub(super) fn reset(&self) {
        self.state().0.reset();
    }

    pub(super) fn project(&self, bytes: &[u8], scope: &Scope) -> Option<AttachmentOutput> {
        let output = {
            let (display, policy) = &mut *self.state();
            if bytes.is_empty() {
                display.finish(*policy)?
            } else {
                display.feed(bytes, *policy)
            }
        };
        if let (Some(id), Some(text)) = (self.recording, &output.display) {
            self.recordings
                .append_display(id, text, |units| self.observe_display(scope, id, units));
        }
        (!output.raw.is_empty()
            || output.display.as_ref().is_some_and(|text| !text.is_empty())
            || !output.mouse_tracking_changes.is_empty())
        .then_some(output)
    }

    fn observe_display(&self, scope: &Scope, recording: RequestId, units: &[u16]) {
        // A retired attachment cannot satisfy waits registered for its successor.
        if self.waits.watching_output(&self.session) {
            let _ = scope.with_current(true, |_| {
                self.waits
                    .observe_recording(&self.session, recording.get(), units)
            });
        }
    }
}

#[derive(Default)]
pub(super) struct Display {
    utf8: TerminalUtf8,
    focus_carry: String,
    controls: LiveTerminalFilter,
}

impl Display {
    pub(super) fn feed(&mut self, bytes: &[u8], policy: AttachmentPolicy) -> AttachmentOutput {
        let mut raw = std::mem::take(&mut self.focus_carry);
        raw.push_str(&self.utf8.feed(bytes));
        if let Some(start) = focus_prefix(&raw) {
            self.focus_carry = raw.split_off(start);
        }
        if raw.contains('\x0c') {
            raw.retain(|ch| ch != '\x0c');
        }
        for sequence in FOCUS {
            if raw.contains(sequence) {
                raw = raw.replace(sequence, "");
            }
        }
        self.render(raw, policy)
    }

    pub(super) fn finish(&mut self, policy: AttachmentPolicy) -> Option<AttachmentOutput> {
        self.focus_carry.clear();
        let text = self.utf8.finish();
        (!text.is_empty()).then(|| self.render(text, policy))
    }

    pub(super) fn reset(&mut self) {
        self.focus_carry.clear();
        self.controls.reset();
    }

    fn render(&mut self, raw: String, policy: AttachmentPolicy) -> AttachmentOutput {
        let policy = match policy {
            AttachmentPolicy::AlternateScreen => ControlPolicy::AlternateScreen,
            AttachmentPolicy::AlternateScreenAndMouse => ControlPolicy::AlternateScreenAndMouse,
            AttachmentPolicy::Full => ControlPolicy::Full,
        };
        let units: Vec<u16> = raw.encode_utf16().collect();
        let (display, changes) = match self.controls.feed(&units, policy) {
            LiveTerminalOutput::Original => (Some(raw.clone()), Vec::new()),
            LiveTerminalOutput::Deferred => (None, Vec::new()),
            LiveTerminalOutput::Filtered {
                text,
                mouse_tracking_changes,
            } => (
                Some(String::from_utf16_lossy(&text)),
                mouse_tracking_changes,
            ),
        };
        AttachmentOutput {
            raw,
            display,
            mouse_tracking_changes: changes,
        }
    }
}

fn focus_prefix(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let start = bytes.len().saturating_sub(MAX_FOCUS_PREFIX);
    let offset = start + bytes[start..].iter().rposition(|byte| *byte == b'\x1b')?;
    let suffix = &raw[offset..];
    FOCUS
        .iter()
        .any(|sequence| sequence.len() > suffix.len() && sequence.starts_with(suffix))
        .then_some(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_split_focus_unicode_and_mouse_without_changing_activity_text() {
        let mut output = Display::default();
        let mode = AttachmentPolicy::Full;
        let first = output.feed(b"\x0c\x1b[?100", mode);
        assert!(first.raw.is_empty());
        let second = output.feed(b"4h\xf0\x9f", mode);
        assert!(second.raw.is_empty());
        let third = output.feed(b"\x99\x82\x1b[?1000h", mode);
        assert_eq!(third.raw, "🙂\x1b[?1000h");
        assert_eq!(third.display.as_deref(), Some("🙂"));
        assert_eq!(third.mouse_tracking_changes, [true]);
        output.reset();
        assert!(
            output
                .feed(b"\x1b[?1000l", mode)
                .mouse_tracking_changes
                .is_empty()
        );
    }
}
