//! Normalize historical redraws and entry banners for a terminal replay.
use crate::terminal_control::ascii_prefix;

fn vpa_positions(buffer: &[u16]) -> impl Iterator<Item = usize> + '_ {
    buffer
        .iter()
        .enumerate()
        .filter_map(|(index, unit)| (*unit == 27 && is_vpa(&buffer[index..])).then_some(index))
}

fn is_vpa(text: &[u16]) -> bool {
    if !ascii_prefix(text, b"\x1b[") {
        return false;
    }
    let count = text[2..]
        .iter()
        .take_while(|unit| matches!(unit, 48..=57))
        .count();
    count != 0 && text.get(2 + count) == Some(&100)
}

pub(super) fn collapse_redraws(buffer: &mut Vec<u16>, partial: bool) {
    const FRAME_GAP: usize = 8 * 1024;
    const MIN_BLOAT_SIZE: usize = 32 * 1024;
    let enabled = vpa_positions(buffer).take(10).count() == 10;
    if !enabled && !partial {
        return;
    }
    let mut collapsed = Vec::new();
    let mut finish = |start: usize, end: usize| {
        // An omitted cursor position can extend only the first run. Every
        // run preserves its last cursor position, even when it collapses.
        if partial && start < FRAME_GAP {
            collapsed.push(0..end);
        } else if end - start >= MIN_BLOAT_SIZE {
            collapsed.push(start..end);
        }
    };
    let mut positions = vpa_positions(buffer);
    let Some(mut start) = positions.next() else {
        return;
    };
    let mut end = start;
    for position in positions {
        if position - end > FRAME_GAP {
            finish(start, end);
            start = position;
        }
        end = position;
    }
    finish(start, end);
    if !enabled {
        // The omitted prefix decides whether the ten-position threshold
        // is met. Only the suffix beyond every possible deletion is certain.
        if let Some(gap) = collapsed.last() {
            super::discard_prefix(buffer, gap.end);
        }
        return;
    }
    remove_ranges(buffer, collapsed);
}

fn remove_ranges(buffer: &mut Vec<u16>, collapsed: Vec<std::ops::Range<usize>>) {
    let mut source = 0;
    let mut target = 0;
    for gap in collapsed {
        buffer.copy_within(source..gap.start, target);
        target += gap.start - source;
        source = gap.end;
    }
    if source != 0 {
        buffer.copy_within(source.., target);
        buffer.truncate(target + buffer.len() - source);
    }
}

pub(super) fn skip_to_banner(buffer: &mut Vec<u16>) {
    let Some(banner) = buffer
        .windows(9)
        .position(|window| ascii_prefix(window, b"\x1b[1mClaud"))
    else {
        return;
    };
    if let Some(line_end) = buffer[..banner]
        .iter()
        .rposition(|unit| *unit == u16::from(b'\n'))
    {
        buffer.drain(..=line_end);
    }
}
