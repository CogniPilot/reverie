use super::*;
use crate::terminal_buffer::TerminalBuffer;
use std::time::{Duration, Instant};

const UNITS: usize = 32 * 1024 * 1024;
const SAMPLES: usize = 21;

fn recording() -> TerminalBuffer {
    // Keep the frame groups separate, as in a CLI that periodically repaints.
    let mut page = utf16("\x1b[2d\x1b[1mprogress 🙂\x1b[0m\r\n\x1b[?1049h\x1b[?1000l\x1b[3J");
    while page.len() < 16 * 1024 {
        page.extend("   3 jobs running   \x1b[32mready\x1b[0m\r\n".encode_utf16());
    }
    page.truncate(16 * 1024);
    let mut buffer = TerminalBuffer::new(UNITS, UNITS);
    for _ in 0..UNITS / page.len() {
        buffer.append(&page);
    }
    assert_eq!(buffer.len(), UNITS);
    buffer
}

fn sample(
    recording: &TerminalBuffer,
    visible: &[u16],
    source: ReplaySource,
    tail: usize,
) -> Duration {
    let full = (source == ReplaySource::FullHistory).then_some("1");
    let query = utf16(&tail.to_string());
    let request = ReplayRequest::new(full, None, Some(&query), None, 1000, UNITS);
    let started = Instant::now();
    let text = ReplayText::Blocks(recording);
    let (history, pane) = match source {
        ReplaySource::History => (text, None),
        ReplaySource::Visible => (text, Some(capture(visible))),
        ReplaySource::FullHistory => (
            ReplayText::Units(&[]),
            Some(ReplayCapture {
                text,
                ..capture(&[])
            }),
        ),
    };
    let replay = request.compose(ReplayInput {
        controls: ControlPolicy::Full,
        collapse_redraws: true,
        recording: history,
        capture: pane,
        remote: false,
    });
    let elapsed = started.elapsed();
    assert_eq!(replay.source, source);
    let extra = if source == ReplaySource::Visible {
        CLEAR_VIEWPORT.len() + visible.len()
    } else {
        0
    };
    assert_eq!(replay.full_size, UNITS + extra);
    assert_eq!(
        replay.truncation,
        Some(if extra == 0 {
            Truncation::Tail
        } else {
            Truncation::Capped
        })
    );
    assert!((tail - 128..=tail).contains(&replay.buffer.len()));
    if source == ReplaySource::Visible {
        assert!(replay.buffer.ends_with(visible));
    }
    elapsed
}

#[test]
#[ignore = "release timing gate for large terminal recordings"]
fn large_terminal_replays_stay_under_one_second() {
    let recording = recording();
    let visible = utf16("active screen\r\n❯ ");
    let mut misses = 0;
    println!("\n| Replay source | Tail units | Samples | Median ms | P95 ms | Max ms | Over 1 s |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: | ---: |");
    for source in [
        ReplaySource::History,
        ReplaySource::Visible,
        ReplaySource::FullHistory,
    ] {
        for tail in [4096, 1024 * 1024] {
            let mut times: [_; SAMPLES] =
                std::array::from_fn(|_| sample(&recording, &visible, source, tail));
            times.sort_unstable();
            let ms = |time: Duration| time.as_secs_f64() * 1000.0;
            let over = times
                .iter()
                .filter(|time| **time > Duration::from_secs(1))
                .count();
            misses += over;
            println!(
                "| {} | {tail} | {SAMPLES} | {:.3} | {:.3} | {:.3} | {over} |",
                source.as_str(),
                ms(times[(SAMPLES - 1) / 2]),
                ms(times[(95 * SAMPLES).div_ceil(100) - 1]),
                ms(times[SAMPLES - 1])
            );
        }
    }
    assert_eq!(misses, 0, "slow replay requests");
}
