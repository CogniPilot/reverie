use super::*;
use crate::terminal_buffer::TerminalBuffer;
use text::Chunks;

fn snapshot(text: &[u16]) -> TerminalBuffer {
    let mut buffer = TerminalBuffer::new(text.len() + 1, text.len());
    for chunk in text.chunks(513) {
        buffer.append(chunk);
    }
    buffer
}

#[test]
fn cap_can_split_the_clear_sequence_and_either_snapshot() {
    let recording = utf16("history\r\n🙂");
    let pane = utf16("🙂\nvisible");
    let all = [recording.as_slice(), CLEAR_VIEWPORT, &pane].concat();
    let history = snapshot(&recording);
    let live = snapshot(&pane);
    for cap in 1..=all.len() + 1 {
        let request = ReplayRequest::new(None, None, None, None, 500, cap);
        let mut framed = input(&[], Some(&[]));
        framed.recording = ReplayText::Blocks(&history);
        framed.capture.as_mut().unwrap().text = ReplayText::Blocks(&live);
        let replay = request.compose(framed);
        let expected = request.compose(input(&all, None));
        assert_eq!(replay.buffer, expected.buffer, "cap {cap}");
        assert_eq!(replay.full_size, all.len());
        assert_eq!(replay.truncation, expected.truncation);
        assert_eq!(replay.source, ReplaySource::Visible);
    }
}

// A probe may omit a prefix only if the complete path will take the tail
// branch and exactly the same units remain for final line alignment.
fn compare(chunks: &Chunks<'_>, policy: ControlPolicy, tail: usize) {
    let all = chunks.filtered(0, true, policy);
    let window = chunks.filtered(tail, true, policy);
    if window.len() != all.len() {
        assert!(tail > 0 && window.len() > tail && window.len() < all.len());
        assert!(all.ends_with(&window[window.len() - tail..]));
    } else {
        assert!(window == all);
    }
}

#[test]
fn separated_and_crossing_redraw_runs_match_complete_filtering() {
    const TAIL: usize = 64 * 1024;
    let cursor = utf16("\x1b[20d");
    for count in [0, 4, 5, 9, 10, 11, 19] {
        let mut units = utf16("  x\n").repeat(48 * 1024);
        for i in 0..count {
            let at = 101 * 1024 + i * 4608;
            units[at..at + cursor.len()].copy_from_slice(&cursor);
        }
        let history = snapshot(&units);
        for cap in [0, 145 * 1024, 86 * 1024] {
            let chunks = Chunks::new(ReplayText::Blocks(&history), None, cap);
            compare(&chunks, ControlPolicy::Full, TAIL);
            compare(&chunks, ControlPolicy::Preserve, 4096);
        }
    }
}

#[test]
fn omitted_positions_can_enable_an_entire_later_run() {
    let mut prefix = utf16("\x1b[1d").repeat(5);
    let run = utf16("\x1b[1d")
        .into_iter()
        .chain(std::iter::repeat_n(32, 8188))
        .collect::<Vec<_>>();
    prefix.extend(std::iter::repeat_n(32, 96 * 1024));
    prefix.extend(run.repeat(5));
    let chunks = Chunks::new(ReplayText::Units(&prefix), None, 0);
    compare(&chunks, ControlPolicy::Full, 40 * 1024);
    let filtered = chunks.filtered(0, true, ControlPolicy::Full);
    assert_eq!(filtered.len(), prefix.len() - 32 * 1024);
}

#[test]
fn split_and_joined_controls_never_change_the_tail_or_banner_branch() {
    let toggles = utf16("\x1b[?10\x1b[\x1b[?1049h3J00h");
    let mut units = utf16("head\n").repeat(10_000);
    units.extend(toggles.repeat(1400));
    units.extend(utf16(" \n\x1b[1mClaude\n🙂\u{c}"));
    units.extend([0xd800, 27, 91]);
    let history = snapshot(&units);
    for policy in [
        ControlPolicy::Full,
        ControlPolicy::AlternateScreen,
        ControlPolicy::AlternateScreenAndMouse,
    ] {
        for cap in [0, 40_000] {
            let chunks = Chunks::new(ReplayText::Blocks(&history), None, cap);
            for tail in [1, 16, 4096, usize::MAX] {
                compare(&chunks, policy, tail);
            }
        }
    }
}

#[test]
fn ordinary_bounded_reads_do_not_copy_the_full_recording() {
    let units = utf16("row\n").repeat(100_000);
    let history = snapshot(&units);
    let chunks = Chunks::new(ReplayText::Blocks(&history), None, 0);
    let short = chunks.filtered(4096, true, ControlPolicy::Full);
    assert!(short.capacity() < units.len() / 4);
    assert!(units.ends_with(&short));
    assert_eq!(chunks.filtered(0, true, ControlPolicy::Full), units);
}
