use super::{MAX_SCREEN_UNITS, js_space, pattern};
use regex_lite::Regex;
use std::sync::LazyLock;

pub const MAX_PROMPT_UNITS: usize = 131_072;
const MAX_CHIPS: usize = 64;
const MAX_MATCH_STEPS: usize = 4_194_304;
const OPAQUE_SLACK: usize = 4;

static PASTE_CHIP: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\[Pasted (?:Content|text)[^\]]*?([0-9]+) chars\]"));
static CLAUDE_CHIP: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^\[Pasted text #[0-9]+(?: \+([0-9]+) lines)?\]$"));
static LINE_BREAK: LazyLock<Regex> = LazyLock::new(|| pattern(r"\r\n|\r|\n"));

/// Indexed Claude chips have no length. Accept a single chip only after a write
/// that started with an observed empty composer and has the expected line count.
pub fn claude_chip_holds_prompt(composer: &str, prompt: &str, allow_opaque: bool) -> Option<bool> {
    let chip = CLAUDE_CHIP.captures(composer)?;
    if !allow_opaque {
        return Some(false);
    }
    let lines = chip
        .get(1)
        .map_or(Some(0), |count| count.as_str().parse::<usize>().ok());
    let Some(lines) = lines else {
        return Some(false);
    };
    let breaks = LINE_BREAK.find_iter(prompt).count();
    let length_agrees = breaks == lines || (prompt.ends_with(['\r', '\n']) && breaks - 1 == lines);
    Some(length_agrees && (prompt.encode_utf16().take(801).count() > 800 || lines >= 3))
}

pub fn placeholder_holds_prompt(composer: &str, prompt: &str, allow_opaque: bool) -> bool {
    rendered_holds_prompt(composer, prompt, allow_opaque, true)
}

#[derive(Clone, Copy)]
enum Piece<'a> {
    Visible(&'a str),
    Opaque(usize),
}

fn pieces(composer: &str) -> Option<(Vec<Piece<'_>>, bool, usize)> {
    let mut pieces = Vec::new();
    let mut offset = 0;
    let mut visible = false;
    let mut chips = 0;
    for captures in PASTE_CHIP.captures_iter(composer) {
        chips += 1;
        if chips > MAX_CHIPS {
            return None;
        }
        let full = captures.get(0)?;
        let count = captures[1]
            .parse::<usize>()
            .ok()
            .filter(|&count| count > 0)?;
        let text = &composer[offset..full.start()];
        visible |= !text.trim_matches(js_space).is_empty();
        pieces.extend([Piece::Visible(text), Piece::Opaque(count)]);
        offset = full.end();
    }
    let tail = &composer[offset..];
    visible |= !tail.trim_matches(js_space).is_empty();
    pieces.push(Piece::Visible(tail));
    Some((pieces, visible, chips))
}

pub(super) fn rendered_holds_prompt(
    composer: &str,
    prompt: &str,
    allow_opaque: bool,
    require_chip: bool,
) -> bool {
    if prompt.encode_utf16().take(MAX_PROMPT_UNITS + 1).count() > MAX_PROMPT_UNITS
        || composer.encode_utf16().take(MAX_SCREEN_UNITS + 1).count() > MAX_SCREEN_UNITS
    {
        return false;
    }
    let Some((pieces, visible, chips)) = pieces(composer) else {
        return false;
    };
    if (require_chip && chips == 0) || (!visible && !allow_opaque) {
        return false;
    }
    let slack = if visible { 0 } else { OPAQUE_SLACK };
    let scalars = prompt.chars().map(u32::from).collect::<Vec<_>>();
    if Matcher::new(&scalars).matches(&pieces, slack) {
        return true;
    }
    // Tool providers count either Unicode scalars or UTF-16 units in their paste chips.
    // Visible text is always compared a complete character at a time.
    let units = prompt.encode_utf16().map(u32::from).collect::<Vec<_>>();
    units.len() != scalars.len() && Matcher::new(&units).matches(&pieces, slack)
}

pub(super) fn visible_holds_prompt(composer: &str, prompt: &str) -> bool {
    let scalars: Vec<_> = prompt.chars().map(u32::from).collect();
    Matcher::new(&scalars).matches(&[Piece::Visible(composer)], 0)
}

struct Matcher<'a> {
    input: &'a [u32],
    positions: Vec<usize>,
    wrapped: Vec<usize>,
    budget: usize,
}

impl<'a> Matcher<'a> {
    fn new(input: &'a [u32]) -> Self {
        Self {
            input,
            positions: vec![0],
            wrapped: Vec::new(),
            budget: MAX_MATCH_STEPS,
        }
    }

    fn matches(mut self, pieces: &[Piece<'_>], slack: usize) -> bool {
        pieces.iter().all(|piece| match *piece {
            Piece::Visible(text) => self.visible(text),
            Piece::Opaque(count) => {
                let end = self.input.len();
                self.positions.retain_mut(|pos| {
                    let next = pos.saturating_add(count);
                    *pos = next.min(end);
                    next <= end + slack
                });
                self.positions.dedup();
                !self.positions.is_empty()
            }
        }) && self.positions.binary_search(&self.input.len()).is_ok()
    }

    fn visible(&mut self, text: &str) -> bool {
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            let Some(budget) = self.budget.checked_sub(self.positions.len()) else {
                return false;
            };
            self.budget = budget;
            if ch == '\n' {
                self.wrap(&mut chars);
            } else {
                self.character(ch);
            }
            if self.positions.is_empty() {
                return false;
            }
        }
        !self.positions.is_empty()
    }

    fn character(&mut self, ch: char) {
        self.positions.retain_mut(|pos| {
            if self.input.get(*pos) != Some(&u32::from(ch)) {
                return false;
            }
            *pos += 1;
            true
        });
    }

    fn wrap(&mut self, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
        // Layout may fold between tokens or inside one, and indent the next row.
        while chars.next_if(|ch| matches!(ch, ' ' | '\t')).is_some() {}
        self.wrapped.clear();
        for &pos in &self.positions {
            self.wrapped.push(pos);
            if self.input.get(pos) == Some(&u32::from(' ')) {
                self.wrapped.push(pos + 1);
            }
        }
        self.wrapped.dedup();
        std::mem::swap(&mut self.positions, &mut self.wrapped);
    }
}
