//! Decisions made while delivering text to a registered interactive composer.
use super::{js_space, pattern};
use regex_lite::Regex;
use std::sync::LazyLock;

const SHORT_TEXT_UNITS: u32 = 120;
pub const KEY_SETTLE_MS: u32 = 50;
pub const OPEN_CODE_PASTE_FLOOR_MS: u32 = 100;
const PASTE_SETTLE_MIN_MS: u32 = 150;
const PASTE_SETTLE_MAX_MS: u32 = 2_000;
const PASTE_POLL_MS: u32 = 50;
const SHELL_FOOTER_READS: u8 = 3;
const SHELL_ESCAPE_LIMIT: u8 = 2;
const ASCII_BANG: u16 = b'!' as u16;
const FULLWIDTH_BANG: u16 = 0xff01;

pub fn settle_budget_ms(units: u32, floor_ms: u32) -> u32 {
    if units <= SHORT_TEXT_UNITS {
        return floor_ms;
    }
    let scaled = PASTE_SETTLE_MIN_MS + units.div_ceil(2);
    scaled.min(PASTE_SETTLE_MAX_MS).max(floor_ms)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PasteDelay {
    pub delay_ms: u32,
    pub read_pane: bool,
}

/// The text is settled once two consecutive known captures agree or the wait expires.
#[derive(Clone, Debug)]
pub struct PasteSettle {
    budget_ms: u32,
    first: Option<PasteDelay>,
    waited_ms: u32,
    previous: Option<Vec<u16>>,
    stable: bool,
}

impl PasteSettle {
    pub fn new(units: u32, floor_ms: u32) -> Self {
        let budget_ms = settle_budget_ms(units, floor_ms);
        let read_pane = units > SHORT_TEXT_UNITS;
        let first = PasteDelay {
            delay_ms: if read_pane {
                PASTE_SETTLE_MIN_MS.max(floor_ms)
            } else {
                budget_ms
            },
            read_pane,
        };
        Self {
            budget_ms,
            first: Some(first),
            waited_ms: 0,
            previous: None,
            stable: false,
        }
    }

    /// Spend the preceding wait's pane observation and choose the next wait.
    pub fn advance(&mut self, screen: Option<Vec<u16>>) -> Option<PasteDelay> {
        if self.stable {
            return None;
        }
        let step = if let Some(first) = self.first.take() {
            first
        } else {
            self.stable = screen.is_some() && screen == self.previous;
            if self.stable || self.waited_ms >= self.budget_ms {
                return None;
            }
            self.previous = screen;
            PasteDelay {
                delay_ms: PASTE_POLL_MS.min(self.budget_ms - self.waited_ms),
                read_pane: true,
            }
        };
        self.waited_ms += step.delay_ms;
        Some(step)
    }

    pub fn waited_ms(&self) -> u32 {
        self.waited_ms
    }
}

/// Guard a typing burst without replacing unrelated UTF-16 code units.
pub fn guard_open_code_text(text: &[u16], keep_leading: bool) -> Vec<u16> {
    let mut guarded = text.to_vec();
    let start = usize::from(keep_leading && guarded.first() == Some(&ASCII_BANG));
    for unit in &mut guarded[start..] {
        if *unit == ASCII_BANG {
            *unit = FULLWIDTH_BANG;
        }
    }
    guarded
}

pub fn open_code_shell_footer(capture: &str) -> bool {
    static FOOTER: LazyLock<Regex> = LazyLock::new(|| pattern("esc +exit +shell +mode"));
    let trimmed = capture.trim_end_matches(js_space);
    let tail = trimmed
        .rmatch_indices('\n')
        .nth(7)
        .map_or(trimmed, |(at, _)| &trimmed[at + 1..]);
    let normalized: String = tail
        .chars()
        .map(|ch| {
            if js_space(ch) {
                ' '
            } else {
                ch.to_ascii_lowercase()
            }
        })
        .collect();
    FOOTER.is_match(&normalized)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellStep {
    ReadAgain,
    Escape,
    Ready,
    Blocked,
}

impl ShellStep {
    pub fn delay_ms(self) -> u32 {
        match self {
            Self::ReadAgain => 50,
            Self::Escape => 120,
            Self::Ready | Self::Blocked => 0,
        }
    }
}

/// Track the footer reads and Escapes belonging to one OpenCode delivery.
pub struct OpenCodeShellGuard {
    clear_reads: u8,
    escapes: u8,
    finished: Option<ShellStep>,
}

impl OpenCodeShellGuard {
    /// An explicit leading shell key from a person is intentional.
    pub fn for_delivery(text: &[u16], person: bool) -> Self {
        let deliberate_shell = person && text.first() == Some(&ASCII_BANG);
        Self {
            clear_reads: 0,
            escapes: 0,
            finished: deliberate_shell.then_some(ShellStep::Ready),
        }
    }

    pub fn needs_footer(&self) -> bool {
        self.finished.is_none()
    }

    pub fn observe(&mut self, shell_visible: bool) -> ShellStep {
        if let Some(step) = self.finished {
            return step;
        }
        if shell_visible {
            return self.shell_visible();
        }
        self.clear_reads += 1;
        if self.clear_reads == SHELL_FOOTER_READS {
            self.finished = Some(ShellStep::Ready);
            return ShellStep::Ready;
        }
        ShellStep::ReadAgain
    }

    fn shell_visible(&mut self) -> ShellStep {
        if self.escapes == SHELL_ESCAPE_LIMIT {
            self.finished = Some(ShellStep::Blocked);
            return ShellStep::Blocked;
        }
        self.escapes += 1;
        self.clear_reads = 0;
        ShellStep::Escape
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_capture_does_not_settle_a_paste() {
        let mut paste = PasteSettle::new(600, KEY_SETTLE_MS);
        assert_eq!(paste.advance(None).unwrap().delay_ms, 150);
        assert_eq!(paste.advance(None).unwrap().delay_ms, 50);
        assert_eq!(paste.advance(None).unwrap().delay_ms, 50);
        assert_eq!(paste.advance(Some(vec![36])).unwrap().delay_ms, 50);
        assert_eq!(paste.advance(Some(vec![36])), None);
        assert_eq!(paste.waited_ms(), 300);
    }

    #[test]
    fn escape_budget_is_not_reset_by_a_clear_frame() {
        let mut guard = OpenCodeShellGuard::for_delivery(&[], false);
        assert_eq!(guard.observe(true), ShellStep::Escape);
        assert_eq!(guard.observe(false), ShellStep::ReadAgain);
        assert_eq!(guard.observe(true), ShellStep::Escape);
        assert_eq!(guard.observe(false), ShellStep::ReadAgain);
        assert_eq!(guard.observe(false), ShellStep::ReadAgain);
        assert_eq!(guard.observe(true), ShellStep::Blocked);
        assert_eq!(guard.observe(false), ShellStep::Blocked);
    }

    #[test]
    fn shell_guard_preserves_intentional_leading_bang_and_non_scalar_units() {
        let input = [ASCII_BANG, 0xd800, ASCII_BANG];
        assert!(!OpenCodeShellGuard::for_delivery(&input, true).needs_footer());
        assert_eq!(
            guard_open_code_text(&input, true),
            [ASCII_BANG, 0xd800, FULLWIDTH_BANG]
        );
        assert_eq!(
            guard_open_code_text(&input, false),
            [FULLWIDTH_BANG, 0xd800, FULLWIDTH_BANG]
        );
        assert!(open_code_shell_footer("esc\u{feff}Exit Shell Mode\n"));
        assert!(!open_code_shell_footer("esc\u{85}Exit Shell Mode"));
    }
}
