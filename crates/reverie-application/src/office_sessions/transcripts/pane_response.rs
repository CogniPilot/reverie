//! Render a terminal-backed conversation off the Office event loop. The paired
//! front and direct listener consume the same immutable recording snapshot.
mod blocks;
mod clean;
mod lines;
#[cfg(test)]
mod tests;

use super::{
    observations::blank,
    response_wire::{string, trim},
};
use blocks::{Blocks, Kind};
use reverie_contracts::js_json::Object;
use reverie_core::terminal_buffer::TerminalBuffer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Claude,
    Codex,
    DeepSeek,
    Pane,
}

/// Preserve the response viewer's supported panes. A remote or boxed DeepSeek
/// harness never writes to the local transcript directory.
pub fn source(mode: &str, local: bool, transcript: Option<&str>) -> Source {
    match transcript {
        Some("codex-rollout") => Source::Codex,
        Some("deepseek-zstd") if local => Source::DeepSeek,
        _ if matches!(
            mode,
            "codex" | "gemini" | "opencode" | "antigravity" | "pi" | "grok" | "deepseek"
        ) =>
        {
            Source::Pane
        }
        _ => Source::Claude,
    }
}

pub fn from_recording(recording: Option<&TerminalBuffer>, full: bool) -> Object {
    let units = recording
        .map(|buffer| buffer.tail(buffer.len()))
        .unwrap_or_default();
    from_units(units, full)
}

pub fn from_units(units: Vec<u16>, full: bool) -> Object {
    let cleaned = clean::recording(units);
    let mut rows = trim(&cleaned)
        .split(|&v| v == 10)
        .skip_while(|line| lines::startup(line));
    let mut blocks = Blocks::new(full);
    while let Some(line) = rows.next() {
        consume(&mut blocks, line, || {
            rows.clone()
                .map(trim)
                .find(|next| !next.is_empty())
                .is_some_and(lines::box_drawing)
        });
    }
    blocks.finish()
}

fn consume(blocks: &mut Blocks, line: &[u16], next_box: impl FnOnce() -> bool) {
    let text = trim(line);
    if text.is_empty() {
        if let Some(kind) = blocks.kind() {
            blocks.push(kind, &[]);
        }
    } else if blocks.kind() == Some(Kind::Prompt) && lines::prompt_continuation(line) {
        blocks.push(Kind::Prompt, line);
    } else if lines::separator(text) {
        blocks.flush();
    } else if let Some(prompt) = text.strip_prefix(&[lines::PROMPT]) {
        blocks.flush();
        blocks.push(Kind::Prompt, trim(prompt));
    } else if lines::tool(text, next_box)
        || blocks.kind() == Some(Kind::Tool)
            && (lines::box_drawing(text) || lines::indented(line, 2))
    {
        blocks.push(Kind::Tool, line);
    } else if let Some(label) = lines::divider(text) {
        blocks.push(Kind::Status, label);
    } else if lines::status(text) {
        blocks.push(Kind::Status, text);
    } else {
        blocks.push(Kind::Response, line);
    }
}
