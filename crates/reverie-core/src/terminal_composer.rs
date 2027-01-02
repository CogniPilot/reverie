//! Interpret styled captures before admitting input to an interactive composer.
pub mod admission;
pub mod approval;
pub mod delivery;
mod framed;
mod prompt;
mod style;
#[cfg(test)]
mod tests;
pub mod verification;

pub use framed::claude_background_composer;
pub(crate) use framed::claude_working_line;
pub use prompt::{MAX_PROMPT_UNITS, claude_chip_holds_prompt, placeholder_holds_prompt};

use regex_lite::Regex;
use std::{borrow::Cow, sync::LazyLock};

pub const MAX_SCREEN_UNITS: usize = 1_048_576;

/// Decode only a bounded, complete UTF-16 observation; invalid input remains unknown.
pub fn decode(units: &[u16], limit: usize) -> Option<String> {
    if units.len() > limit {
        return None;
    }
    String::from_utf16(units).ok()
}
const CLAUDE: &str = "❯";
const CODEX: &str = "›";

static ANSI: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\x1b(?:\[[0-9;?]*[A-Za-z]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[=>])"));
static CODEX_DIM: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?m)^((?:\x1b\[[0-9;]*m)*›(?:\x1b\[[0-9;]*m)* ?)\x1b\[2m[^\x1b\n]*\x1b\[(?:0|22)?m")
});
static CODEX_BORDER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^\x1b\[(?:38;2;128;128;128|38;5;244)m─{2,}$"));
static CLAUDE_VERSION: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"Claude Code v[0-9]+\.[0-9]+\.[0-9]+"));
static CLAUDE_BUSY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"…\s*\((?:[0-9]+h\s+)?(?:[0-9]+m\s+)?[0-9]+s\b"));
static CLAUDE_WELCOME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?m)^((?:\x1b\[[0-9;]*m)*❯[ \u{a0}]+)\x1b\[7mT\x1b\[0;2mry\x1b\[0m(?:[ \t]|\x1b\[2m[^\x1b\r\n]+\x1b\[0m)+$",
    )
});
static CLAUDE_EXAMPLE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"^❯[ \u{a0}]+Try "[^"\r\n]{1,180}"$"#));

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("static composer pattern")
}

pub fn strip_ansi(screen: &str) -> Cow<'_, str> {
    ANSI.replace_all(screen, "")
}

/// Use the same sequence recognizer for captures that retain lone UTF-16 units.
pub fn strip_ansi_units(screen: &[u16]) -> Cow<'_, [u16]> {
    if !screen.contains(&0x1b) {
        return Cow::Borrowed(screen);
    }
    let text = String::from_utf16_lossy(screen);
    let mut kept = Vec::with_capacity(screen.len());
    let mut byte = 0;
    let mut unit = 0;
    for sequence in ANSI.find_iter(&text) {
        let next = unit + text[byte..sequence.start()].encode_utf16().count();
        kept.extend_from_slice(&screen[unit..next]);
        unit = next + sequence.as_str().encode_utf16().count();
        byte = sequence.end();
    }
    kept.extend_from_slice(&screen[unit..]);
    Cow::Owned(kept)
}

pub fn js_space(ch: char) -> bool {
    u16::try_from(u32::from(ch)).is_ok_and(crate::chat_message::whitespace)
}

pub fn glyph_verified(glyph: &str) -> bool {
    matches!(glyph, CLAUDE | CODEX)
}

pub fn glyph_for_mode(mode: &[u16]) -> Option<&'static str> {
    [("claude", CLAUDE), ("codex", CODEX)]
        .into_iter()
        .find_map(|(name, glyph)| {
            mode.iter()
                .copied()
                .eq(name.encode_utf16())
                .then_some(glyph)
        })
}

/// The contents of the final composer. `None` means the boundary is ambiguous.
pub fn body(screen: &str, glyph: &str) -> Option<String> {
    parse(screen, glyph).map(|composer| composer.text)
}

struct Composer {
    text: String,
    first_row: usize,
    last_row: usize,
}

fn parse(screen: &str, glyph: &str) -> Option<Composer> {
    if glyph.is_empty()
        || screen.encode_utf16().take(MAX_SCREEN_UNITS + 1).count() > MAX_SCREEN_UNITS
    {
        return None;
    }
    let marked = mark_placeholders(screen, glyph);
    let plain = strip_ansi(&marked);
    let lines: Vec<_> = plain.split('\n').collect();
    let mut end = transcript_end(&lines, glyph)?;
    let mut prompts = lines[..end]
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(index, line)| {
            let line = if glyph == CODEX {
                line
            } else {
                line.trim_start_matches(js_space)
            };
            line.starts_with(glyph).then_some(index)
        });
    let last = prompts.next()?;
    if glyph == CODEX {
        if let Some(previous) = prompts.next()
            && !lines[previous + 1..last]
                .iter()
                .any(|line| line.starts_with(['•', '●', '✻', '■', '⚠']))
            && !style::codex_echo_then_prompt(screen, previous, last)
        {
            return None;
        }
        if has_matching_borders(&marked, last, end) {
            end -= 1;
        }
    }
    let first = lines[last]
        .trim_start_matches(js_space)
        .strip_prefix(glyph)?;
    Some(collect_body(screen, &lines[..end], glyph, last, first))
}

fn mark_placeholders<'a>(screen: &'a str, glyph: &str) -> Cow<'a, str> {
    match glyph {
        CODEX => CODEX_DIM.replace_all(screen, "$1"),
        CLAUDE if CLAUDE_VERSION.is_match(&ANSI.replace_all(screen, "")) => CLAUDE_WELCOME
            .replace_all(screen, |captures: &regex_lite::Captures<'_>| {
                let row = &captures[0];
                if CLAUDE_EXAMPLE.is_match(&ANSI.replace_all(row, "")) {
                    captures[1].to_owned()
                } else {
                    row.to_owned()
                }
            }),
        _ => Cow::Borrowed(screen),
    }
}

fn transcript_end(lines: &[&str], glyph: &str) -> Option<usize> {
    if glyph != CODEX {
        return Some(lines.len());
    }
    let mut footers = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| codex_footer(line));
    let (end, _) = footers.next()?;
    footers.next().is_none().then_some(end)
}

fn codex_footer(line: &str) -> bool {
    let parts = line
        .trim_matches(js_space)
        .split(js_space)
        .filter(|part| !part.is_empty());
    let mut parts = parts.peekable();
    let Some(model) = parts.next() else {
        return false;
    };
    if model.len() > 80
        || !model.as_bytes()[0].is_ascii_alphanumeric()
        || !model
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"_.:/@+-".contains(&ch))
    {
        return false;
    }
    if parts.peek().is_some_and(|&part| part != "·")
        && !parts
            .next()
            .unwrap_or_default()
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"_()-".contains(&ch))
    {
        return false;
    }
    parts.next() == Some("·")
        && parts
            .next()
            .is_some_and(|part| part.starts_with('/') || part.starts_with("~/"))
}

fn has_matching_borders(screen: &str, last: usize, end: usize) -> bool {
    if last == 0 || end <= last + 1 {
        return false;
    }
    let mut lines = screen
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let top = lines.nth(last - 1);
    lines
        .nth(end - last - 1)
        .is_some_and(|bottom| top == Some(bottom) && CODEX_BORDER.is_match(bottom))
}

fn collect_body(screen: &str, lines: &[&str], glyph: &str, last: usize, first: &str) -> Composer {
    let mut body = first.trim_start_matches(js_space).to_owned();
    let mut tail = last;
    let mut last_row = last;
    let mut ruled = false;
    for line in &lines[last + 1..] {
        if glyph != CODEX
            && (line.starts_with(['─', '━', '═', '╭', '╮', '╰', '╯'])
                || line.trim_matches(js_space).starts_with("⏵⏵"))
        {
            ruled = line.starts_with(['─', '━', '═']);
            break;
        }
        body.push('\n');
        body.push_str(line);
        tail += 1;
        if !line.trim_matches(js_space).is_empty() {
            last_row = tail;
        }
    }
    let body = body.trim_matches(js_space);
    let text = if glyph == CLAUDE && ruled && !body.is_empty() {
        if style::claude_suggestion(screen, last, tail) {
            String::new()
        } else {
            // A dim suggested prompt is not text in the composer.
            style::claude_typed(screen, last, tail).unwrap_or_else(|| body.to_owned())
        }
    } else {
        body.to_owned()
    };
    Composer {
        text,
        first_row: last,
        last_row,
    }
}

/// The original complete prompt is visible, the composer is empty, or neither is proven.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptEvidence {
    Present,
    Empty,
    Unverified,
}

pub fn prompt_evidence(
    screen: &str,
    prompt: &str,
    glyph: &str,
    allow_opaque: bool,
) -> PromptEvidence {
    optional_prompt_evidence(screen, Some(prompt), glyph, allow_opaque)
}

/// A prompt that could not be decoded or kept can only prove that the composer is empty.
pub fn optional_prompt_evidence(
    screen: &str,
    prompt: Option<&str>,
    glyph: &str,
    allow_opaque: bool,
) -> PromptEvidence {
    let Some(composer) = body(screen, glyph) else {
        return PromptEvidence::Unverified;
    };
    match prompt {
        Some(prompt) => classify(&composer, prompt, allow_opaque),
        None if composer.is_empty() => PromptEvidence::Empty,
        None => PromptEvidence::Unverified,
    }
}

/// Screen evidence for standalone input. A stale prompt outside the active
/// cursor's rows cannot authorize typing or Enter.
pub fn focused_prompt_evidence(
    screen: &str,
    prompt: &str,
    glyph: &str,
    cursor_row: usize,
) -> PromptEvidence {
    focused_prompt(screen, prompt, glyph, cursor_row)
        .map_or(PromptEvidence::Unverified, |(_, evidence)| evidence)
}

pub(crate) fn focused_prompt(
    screen: &str,
    prompt: &str,
    glyph: &str,
    cursor_row: usize,
) -> Option<(usize, PromptEvidence)> {
    let composer = parse(screen, glyph)?;
    if !(composer.first_row..=composer.last_row).contains(&cursor_row) {
        return None;
    }
    let evidence = if composer.text.is_empty() {
        PromptEvidence::Empty
    } else if prompt.encode_utf16().take(MAX_PROMPT_UNITS + 1).count() <= MAX_PROMPT_UNITS
        && prompt::visible_holds_prompt(&composer.text, prompt)
    {
        PromptEvidence::Present
    } else {
        PromptEvidence::Unverified
    };
    Some((composer.first_row, evidence))
}

/// Rows above the final composer that hold the provider's live turn status.
const STATUS_ROWS: usize = 6;

/// Whether the provider shows a turn running now. Only its live status is
/// read: the interrupt hint in the bottom rows, and the rows just above the
/// final composer (and its top rule), where Claude draws its spinner
/// (`✶ Boogieing… (55s · ↓ 3.0k tokens)`) and Codex its `Working (3s • esc to
/// interrupt)`. Claude Code 2.1.346 hides the interrupt hint while the
/// composer holds text, so the hint alone misses such a turn. Text in the
/// composer and transcript rows higher up are never read as a turn.
pub fn turn_running(screen: &str, glyph: &str) -> bool {
    if screen.encode_utf16().take(MAX_SCREEN_UNITS + 1).count() > MAX_SCREEN_UNITS {
        return false;
    }
    let plain = strip_ansi(screen);
    let Some(composer) = parse(screen, glyph) else {
        return admission::interrupt_hint(&plain);
    };
    let rows: Vec<_> = plain.split('\n').collect();
    // Below the composer: only its footer, where the hint is drawn.
    if admission::interrupt_hint(&rows[composer.last_row + 1..].join("\n")) {
        return true;
    }
    let mut top = composer.first_row;
    if top > 0 && admission::horizontal_rule(rows[top - 1].trim_matches(js_space)) {
        top -= 1;
    }
    rows[top.saturating_sub(STATUS_ROWS)..top]
        .iter()
        .any(|row| claude_working_line(row))
}

/// A wake also requires the stock provider's visible idle chrome. A prompt
/// glyph alone can belong to a permission dialog or an active turn.
pub fn ready_for_wake(screen: &str, glyph: &str) -> bool {
    if screen.encode_utf16().take(MAX_SCREEN_UNITS + 1).count() > MAX_SCREEN_UNITS {
        return false;
    }
    let plain = ANSI.replace_all(screen, "");
    if plain.contains("esc to interrupt") || plain.contains("Esc to interrupt") {
        return false;
    }
    if admission::screen_refusal(&plain).is_some() {
        return false;
    }
    let mut tail = plain
        .lines()
        .rev()
        .map(|line| line.trim_start_matches(js_space))
        .filter(|line| !line.is_empty())
        .take(8);
    match glyph {
        CLAUDE => {
            !CLAUDE_BUSY.is_match(&plain)
                && tail.any(|line| line.starts_with('⏵') && line.contains("shift+tab"))
        }
        CODEX => tail.any(|line| {
            line.starts_with("? for shortcuts")
                || line.starts_with("← for agents · ? for shortcuts")
        }),
        _ => false,
    }
}

fn classify(composer: &str, prompt: &str, allow_opaque: bool) -> PromptEvidence {
    if composer.is_empty() {
        return PromptEvidence::Empty;
    }
    if prompt.encode_utf16().take(MAX_PROMPT_UNITS + 1).count() > MAX_PROMPT_UNITS {
        return PromptEvidence::Unverified;
    }
    let matches = claude_chip_holds_prompt(composer, prompt, allow_opaque)
        .unwrap_or_else(|| prompt::rendered_holds_prompt(composer, prompt, allow_opaque, false));
    if matches {
        PromptEvidence::Present
    } else {
        PromptEvidence::Unverified
    }
}
