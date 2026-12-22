//! Render tmux's bounded observations as a terminal replay.
use super::pane_capture::PaneFrame;
use regex::Regex;
use reverie_contracts::tmux_panes::PaneGeometry;
use std::{borrow::Cow, fmt::Write, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;
mod cells;
use cells::cell_width;

const RESET: &str = "\x1b[0m";

pub struct RemotePaneHistory {
    pub scrollback: String,
    pub screen: Option<String>,
}

pub enum ReplayMode {
    Visible,
    Scrollback {
        lines: u32,
        max_bytes: u32,
        remote: Option<RemotePaneHistory>,
    },
}

pub(super) fn render(frame: PaneFrame, mode: ReplayMode) -> PaneFrame {
    let PaneFrame { geometry, text } = frame;
    let text = match mode {
        ReplayMode::Visible => visible_frame(&text, geometry.as_ref()),
        ReplayMode::Scrollback { remote, .. } => {
            let text = remote
                .as_ref()
                .map_or(Cow::Borrowed(text.as_str()), |remote| {
                    join_history(remote, &text)
                });
            history_frame(&text, geometry.as_ref())
        }
    };
    PaneFrame { geometry, text }
}

fn visible_frame(raw: &str, geometry: Option<&PaneGeometry>) -> String {
    let raw = raw.trim_end_matches('\n');
    let Some(geometry) = geometry else {
        return normalize_eol(raw);
    };
    let cols = geometry.cols.max(1);
    let rows = geometry.rows.max(1);
    let mut output = String::new();
    for (row, line) in raw.split('\n').take(rows as usize).enumerate() {
        let _ = write!(output, "\x1b[{};1H", row + 1);
        paint_row(&mut output, line, cols as usize);
    }
    // Addressing the next row or cursor explicitly cancels pending autowrap.
    let x = geometry.cursor_x.min(cols - 1) + 1;
    let y = geometry.cursor_y.min(rows - 1) + 1;
    let _ = write!(output, "\x1b[{y};{x}H");
    output
}

fn paint_row(output: &mut String, mut line: &str, mut cols: usize) {
    let mut styled = false;
    while !line.is_empty() {
        let plain_len = line.find('\x1b').unwrap_or(line.len());
        let plain = &line[..plain_len];
        if !paint_text(output, plain, &mut cols) || plain_len == line.len() {
            break;
        }
        let rest = &line[plain_len..];
        let (escape, following) = rest.split_at(escape_len(rest));
        if is_style(escape) {
            output.push_str(escape);
            styled = true;
        }
        line = following;
    }
    if styled {
        output.push_str(RESET);
    }
}

fn paint_text(output: &mut String, text: &str, cols: &mut usize) -> bool {
    for cell in text.graphemes(true) {
        let width = cell_width(cell);
        if width > *cols {
            return false;
        }
        output.push_str(cell);
        *cols -= width;
    }
    true
}

fn escape_len(input: &str) -> usize {
    match input.as_bytes().get(1) {
        Some(b'[') => input.as_bytes()[2..]
            .iter()
            .position(|byte| matches!(byte, 0x40..=0x7e))
            .map_or(input.len(), |index| index + 3),
        Some(b']' | b'P' | b'^' | b'_' | b'X') => {
            let start = &input[2..];
            let bell = start.find('\x07').map_or(start.len(), |end| end + 1);
            let terminator = start.find("\x1b\\").map_or(start.len(), |end| end + 2);
            2 + bell.min(terminator)
        }
        _ => 1 + input[1..].chars().next().map_or(0, char::len_utf8),
    }
}

fn is_style(escape: &str) -> bool {
    escape
        .strip_prefix("\x1b[")
        .and_then(|tail| tail.strip_suffix('m'))
        .is_some_and(|parameters| {
            parameters
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b';' | b':'))
        })
}

fn history_frame(raw: &str, geometry: Option<&PaneGeometry>) -> String {
    let Some(geometry) = geometry else {
        return normalize_eol(raw.trim_end_matches('\n'));
    };
    let raw = raw.strip_suffix('\n').unwrap_or(raw);
    if !has_visible_content(raw) {
        return String::new();
    }
    let mut output = normalize_eol(raw);
    let up = geometry
        .rows
        .saturating_sub(1)
        .saturating_sub(geometry.cursor_y);
    if up > 0 {
        let _ = write!(output, "\x1b[{up}A");
    }
    output.push('\r');
    if geometry.cursor_x > 0 {
        let _ = write!(output, "\x1b[{}C", geometry.cursor_x);
    }
    output
}

fn normalize_eol(raw: &str) -> String {
    let mut output = String::with_capacity(raw.len());
    for line in raw.split_inclusive('\n') {
        match line.strip_suffix('\n') {
            Some(line) => {
                output.push_str(line.strip_suffix('\r').unwrap_or(line));
                output.push_str("\r\n");
            }
            None => output.push_str(line),
        }
    }
    output
}

fn has_visible_content(raw: &str) -> bool {
    static STYLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-9;:]*m").expect("valid SGR regex"));
    STYLE
        .split(raw)
        .any(|part| !part.trim_matches(replay_space).is_empty())
}

// Keep the browser's whitespace semantics at the existing replay boundary.
fn replay_space(ch: char) -> bool {
    ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}')
}

fn rows(text: &str) -> impl Iterator<Item = &str> {
    (!text.is_empty())
        .then(|| text.strip_suffix('\n').unwrap_or(text).split('\n'))
        .into_iter()
        .flatten()
}

fn join_history<'a>(remote: &RemotePaneHistory, frame: &'a str) -> Cow<'a, str> {
    let screen_rows = remote
        .screen
        .as_deref()
        .map(|screen| rows(screen).collect::<Vec<_>>())
        .unwrap_or_default();
    let above = frame_start(&screen_rows, rows(frame)).unwrap_or_default();
    let mut output = String::new();
    append_history(&mut output, &remote.scrollback);
    if above > 0 {
        output.push_str(&screen_rows[..above].join("\n"));
        output.push_str(RESET);
        output.push('\n');
    }
    if output.is_empty() {
        return frame.into();
    }
    output.push_str(frame);
    output.into()
}

fn append_history(output: &mut String, scrollback: &str) {
    if !scrollback.is_empty() {
        output.push_str(scrollback.strip_suffix('\n').unwrap_or(scrollback));
        output.push_str(RESET);
        output.push('\n');
    }
}

fn plain_text(row: &str) -> String {
    static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-_]")
            .expect("valid screen escapes regex")
    });
    ESCAPES
        .replace_all(row, "")
        .trim_end_matches(replay_space)
        .to_owned()
}

fn frame_start<'a>(screen: &[&str], frame: impl Iterator<Item = &'a str>) -> Option<usize> {
    let screen = screen.iter().map(|row| plain_text(row)).collect::<Vec<_>>();
    // Output can fill trailing blanks and change the last content row in flight.
    let last = screen.iter().rposition(|row| !row.is_empty())?;
    let frame = frame.map(plain_text).collect::<Vec<_>>();
    // A short match can duplicate repeated prompts or spinner rows after a round trip.
    (0..last.saturating_sub(2)).find(|start| {
        let overlap = (last - start).min(frame.len());
        overlap >= 3
            && frame[..overlap] == screen[*start..start + overlap]
            && frame[..overlap]
                .iter()
                .filter(|row| !row.is_empty())
                .take(2)
                .count()
                == 2
    })
}

#[cfg(test)]
mod tests;
