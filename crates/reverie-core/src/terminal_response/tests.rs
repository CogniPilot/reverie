use super::*;

mod timing;
mod windows;

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn capture(text: &[u16]) -> ReplayCapture<'_> {
    ReplayCapture {
        text: ReplayText::Units(text),
        size: Some((80, 24)),
        history_lines: Some(100),
    }
}

fn input<'a>(recording: &'a [u16], frame: Option<&'a [u16]>) -> ReplayInput<'a> {
    ReplayInput {
        recording: ReplayText::Units(recording),
        capture: frame.map(capture),
        remote: false,
        controls: ControlPolicy::Preserve,
        collapse_redraws: false,
    }
}

#[test]
fn visible_replay_joins_recording_with_a_cleared_viewport() {
    let request = ReplayRequest::new(None, None, None, None, 1000, 0);
    let replay = request.compose(input(&utf16("recording"), Some(&utf16("pane"))));
    assert_eq!(replay.buffer, utf16("recording\x1b[H\x1b[2Jpane"));
    assert_eq!(replay.source, ReplaySource::Visible);
    assert_eq!(replay.capture_size, Some((80, 24)));
    assert_eq!(replay.pane_history_lines, Some(100));
    assert_eq!(replay.truncation, None);
}

#[test]
fn full_history_preserves_rows_and_caps_precede_an_optional_tail() {
    let tail = utf16("8px");
    let request = ReplayRequest::new(Some("true"), Some("30"), Some(&tail), None, 1000, 14);
    let replay = request.compose(input(
        &utf16("ignored recording"),
        Some(&utf16("\r\nabcdefghijkl\nlast row")),
    ));
    assert_eq!(replay.buffer, utf16("last row"));
    assert!(replay.history_lines_cut);
    assert_eq!(replay.source, ReplaySource::FullHistory);
    assert_eq!(replay.full_size, 23);
    assert_eq!(replay.truncation, Some(Truncation::Capped));
    let request = ReplayRequest::new(Some("1"), None, None, None, 1000, 0);
    let replay = request.compose(input(&[], Some(&utf16("\r\nfirst\x0c line\r\n"))));
    assert_eq!(replay.buffer, utf16("\r\nfirst line\r\n"));
}

#[test]
fn capture_absence_uses_recording_without_pane_geometry_or_depth() {
    let request = ReplayRequest::new(Some("1"), Some("10"), None, None, 1000, 0);
    let recording = utf16("\u{feff}boot\n \x1b[1mClaude\r\nready");
    let replay = request.compose(input(&recording, Some(&[])));
    assert_eq!(replay.buffer, utf16("\x1b[1mClaude\r\nready"));
    assert_eq!(replay.source, ReplaySource::History);
    assert!(!replay.history_lines_cut);
    assert_eq!(replay.capture_size, None);
    assert_eq!(replay.pane_history_lines, None);
}

#[test]
fn alternate_screen_uses_recording_only_with_opt_in_and_without_remote_history() {
    let mut request = ReplayRequest::new(Some("1"), Some("10"), None, Some("recording"), 1000, 0);
    assert!(!request.switch_to_recording(false, false));
    assert!(!request.switch_to_recording(true, true));
    assert_eq!(request.history_lines(), Some(10));
    assert!(request.switch_to_recording(true, false));
    assert_eq!(request.history_lines(), None);
    let frame = utf16("nested");
    let mut remote = input(&[], Some(&frame));
    remote.remote = true;
    assert_eq!(request.compose(remote).pane_history_lines, None);
}

#[test]
fn query_keeps_the_existing_decimal_windows_and_utf16_slice_boundaries() {
    for (lines, expected) in [
        (Some("0007"), 7),
        (Some("0"), 100),
        (Some("15x"), 100),
        (Some(" 15"), 100),
        (Some("0000000001"), 100),
        (Some("200"), 100),
        (None, 100),
    ] {
        let request = ReplayRequest::new(Some("1"), lines, None, None, 100, 0);
        assert_eq!(request.history_lines(), Some(expected));
    }
    let text = utf16("A🙂");
    let tail = utf16("\u{feff}+1px");
    let request = ReplayRequest::new(None, None, Some(&tail), None, 100, 0);
    let replay = request.compose(input(&text, None));
    assert_eq!(replay.full_size, 3);
    assert_eq!(replay.buffer, [0xde42]);
    assert_eq!(replay.truncation, Some(Truncation::Tail));
}
