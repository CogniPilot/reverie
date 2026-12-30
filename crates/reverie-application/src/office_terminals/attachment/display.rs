//! Convert the attached tmux client's byte stream for display and activity.
use super::{
    super::{recordings::Recordings, waits::WaitLane},
    Scope,
};
use reverie_contracts::terminal_lane_v1::{
    AttachmentDisplayOptions, AttachmentOutput, AttachmentPolicy, RequestId, SessionId,
};
use reverie_core::terminal_control::{
    ControlPolicy, LiveTerminalFilter, LiveTerminalOutput, TerminalFocusFilter, TerminalUtf8,
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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

    pub(super) fn with_view<T>(&self, view: RequestId, run: impl FnOnce() -> T) -> Option<T> {
        self.recordings
            .with_display(view, |id| self.records(id).then(run))
            .flatten()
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
    focus: TerminalFocusFilter<u8>,
    controls: LiveTerminalFilter,
}

impl Display {
    pub(super) fn feed(&mut self, bytes: &[u8], policy: AttachmentPolicy) -> AttachmentOutput {
        let raw = self.focus.feed_utf8(self.utf8.feed(bytes), true);
        self.render(raw, policy)
    }

    pub(super) fn finish(&mut self, policy: AttachmentPolicy) -> Option<AttachmentOutput> {
        drop(self.focus.take_pending());
        let text = self.utf8.finish();
        (!text.is_empty()).then(|| self.render(text, policy))
    }

    pub(super) fn reset(&mut self) {
        drop(self.focus.take_pending());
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
