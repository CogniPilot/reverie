use super::{CLAUDE, CODEX, js_space, pattern};
use regex_lite::Regex;
use std::sync::LazyLock;

static OSC: LazyLock<Regex> = LazyLock::new(|| pattern(r"\x1b\][^\x07\x1b\n]*(?:\x07|\x1b\\)"));
static LEADING_SGR: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:\x1b\[[0-9;:]*m)*"));
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\x1b(?:\[([0-9;:]*)m)?"));
static STYLED_CHAR: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\x1b\[([0-9;:]*)m|\x1b|([^\x1b])"));

const BOLD: u16 = 1 << 1;
const FAINT: u16 = 1 << 2;
const INVERSE: u16 = 1 << 7;

#[derive(Default)]
struct Sgr {
    attributes: u16,
    fg: bool,
    bg: bool,
    underline_colour: bool,
    unknown: bool,
}

impl Sgr {
    fn escape(&mut self, params: Option<&str>) {
        let Some(params) = params.filter(|text| !text.contains(':')) else {
            self.unknown = true;
            return;
        };
        let mut params = params.split(';');
        while let Some(raw) = params.next() {
            match raw
                .is_empty()
                .then_some(0)
                .or_else(|| raw.parse::<u16>().ok())
            {
                Some(0) => *self = Self::default(),
                Some(code @ 1..=9) => self.attributes |= 1 << code,
                Some(22) => self.attributes &= !(BOLD | FAINT),
                Some(25) => self.attributes &= !((1 << 5) | (1 << 6)),
                Some(code @ (23 | 24 | 27..=29)) => self.attributes &= !(1 << (code - 20)),
                Some(30..=37 | 90..=97) => self.fg = true,
                Some(40..=47 | 100..=107) => self.bg = true,
                Some(39) => self.fg = false,
                Some(49) => self.bg = false,
                Some(59) => self.underline_colour = false,
                Some(code @ (38 | 48 | 58)) if !self.read_colour(code, &mut params) => {
                    self.unknown = true;
                    return;
                }
                Some(38 | 48 | 58) => {}
                _ => self.unknown = true,
            }
        }
    }

    fn read_colour<'a>(&mut self, code: u16, params: &mut impl Iterator<Item = &'a str>) -> bool {
        let last = match params.next() {
            Some("5") => 0,
            Some("2") => 2,
            _ => return false,
        };
        if params.nth(last).is_none() {
            return false;
        }
        match code {
            38 => self.fg = true,
            48 => self.bg = true,
            _ => self.underline_colour = true,
        }
        true
    }

    fn only_attributes(&self, attributes: u16) -> bool {
        !self.unknown
            && !self.fg
            && !self.bg
            && !self.underline_colour
            && self.attributes == attributes
    }

    fn read_escapes(&mut self, row: &str) {
        for capture in ESCAPE.captures_iter(row) {
            self.escape(capture.get(1).map(|params| params.as_str()));
        }
    }
}

/// A Codex echo is bold and faint. Only the lower, bold-only row can own input.
pub(super) fn codex_echo_then_prompt(screen: &str, previous: usize, last: usize) -> bool {
    let mut sgr = Sgr::default();
    for (index, row) in OSC.replace_all(screen, "").split('\n').enumerate() {
        let lead = LEADING_SGR.find(row).map_or(0, |m| m.end());
        sgr.read_escapes(&row[..lead]);
        let text = &row[lead..];
        if index == previous && !(text.starts_with(CODEX) && sgr.only_attributes(BOLD | FAINT)) {
            return false;
        }
        if index == last {
            return text.starts_with(CODEX) && sgr.only_attributes(BOLD);
        }
        sgr.read_escapes(text);
    }
    false
}

/// A ruled Claude composer with only faint text and an optional leading inverse cursor.
pub(super) fn claude_suggestion(screen: &str, first: usize, last: usize) -> bool {
    if last - first > 16 {
        return false;
    }
    let mut suggestion = Suggestion::default();
    for (index, row) in OSC
        .replace_all(screen, "")
        .split('\n')
        .take(last + 1)
        .enumerate()
    {
        if !suggestion.read_row(row, index >= first, index == first) {
            return false;
        }
        if index == last {
            return suggestion.faint;
        }
    }
    false
}

#[derive(Default)]
struct Suggestion {
    sgr: Sgr,
    seen: usize,
    faint: bool,
}

impl Suggestion {
    fn read_row(&mut self, row: &str, in_composer: bool, mut require_glyph: bool) -> bool {
        for capture in STYLED_CHAR.captures_iter(row) {
            let Some(text) = capture.get(2).map(|text| text.as_str()) else {
                self.sgr.escape(capture.get(1).map(|p| p.as_str()));
                continue;
            };
            if !in_composer || text.starts_with(js_space) {
                continue;
            }
            if require_glyph && text != CLAUDE {
                return false;
            }
            if require_glyph {
                require_glyph = false;
                continue;
            }
            if !self.accept_character() {
                return false;
            }
        }
        !require_glyph
    }

    fn accept_character(&mut self) -> bool {
        self.seen += 1;
        let sgr = &self.sgr;
        if sgr.unknown || sgr.bg || sgr.underline_colour || self.seen > 4096 {
            return false;
        }
        if sgr.attributes == FAINT {
            self.faint = true;
            return true;
        }
        sgr.attributes == INVERSE && self.seen == 1 && !sgr.fg
    }
}

/// The text a person or the office typed into a ruled Claude composer, with a
/// dim suggested prompt after it left out. Claude 2.1.346 draws its suggestion
/// faint (SGR 2, any foreground), alone or after typed text, with the cursor (plain
/// inverse) on its first character; typed text is drawn in the default colour
/// (2026-12-19: a suggestion in an empty composer was read as text). The
/// suggestion has to run to the end of the composer. Any other faint style, a
/// cursor inside it, or text after it: None, and the caller keeps the plain rows.
pub(super) fn claude_typed(screen: &str, first: usize, last: usize) -> Option<String> {
    if last - first > 64 {
        return None;
    }
    let mut sgr = Sgr::default();
    let mut cells = Vec::new();
    let screen = OSC.replace_all(screen, "");
    for (index, row) in screen.split('\n').take(last + 1).enumerate() {
        if index > first {
            cells.push(("\n", Cell::Typed));
        }
        for capture in STYLED_CHAR.captures_iter(row) {
            let Some(text) = capture.get(2).map(|text| text.as_str()) else {
                sgr.escape(capture.get(1).map(|p| p.as_str()));
                continue;
            };
            if index >= first {
                cells.push((text, Cell::of(&sgr)?));
            }
        }
    }
    typed_before_suggestion(&cells)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Cell {
    Typed,
    Suggested,
    Cursor,
}

impl Cell {
    fn of(sgr: &Sgr) -> Option<Self> {
        // As claude_suggestion: a foreground colour is allowed, a background is not.
        if sgr.attributes == FAINT && !sgr.unknown && !sgr.bg && !sgr.underline_colour {
            Some(Self::Suggested)
        } else if sgr.only_attributes(INVERSE) {
            Some(Self::Cursor)
        } else if sgr.unknown || sgr.attributes & FAINT != 0 {
            None
        } else {
            Some(Self::Typed)
        }
    }
}

/// The glyph row's cells first: the text up to a suggestion that runs to the end.
fn typed_before_suggestion(cells: &[(&str, Cell)]) -> Option<String> {
    let start = cells
        .iter()
        .position(|(text, _)| !text.starts_with(js_space))?;
    if cells[start].0 != CLAUDE {
        return None;
    }
    let mut text = String::new();
    let mut suggested = false;
    for (index, &(cell, kind)) in cells.iter().enumerate().skip(start + 1) {
        let leads = kind == Cell::Cursor
            && cells
                .get(index + 1)
                .is_some_and(|next| next.1 == Cell::Suggested);
        if suggested || leads || kind == Cell::Suggested {
            if suggested && kind != Cell::Suggested && !cell.trim_matches(js_space).is_empty() {
                return None;
            }
            suggested = true;
            continue;
        }
        text.push_str(cell);
    }
    Some(text.trim_matches(js_space).to_owned())
}
