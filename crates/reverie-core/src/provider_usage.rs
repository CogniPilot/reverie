//! Provider reset notices, independent of the Office clock and time zone.
mod screen;

pub use screen::{ModelNotice, account_limit, limit_visible, model_family, model_notice};

use crate::chat_message::{WHITESPACE_PATTERN, trim};
use crate::terminal_composer::js_space;
use regex_lite::{Captures, Regex};
use std::sync::LazyLock;

const RESET_WINDOW: usize = 160;
const SNIPPET_LIMIT: usize = 80;
const MAX_WAIT_MS: i64 = 8 * 86_400_000;

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\blimit\s+reached\b|you['’]?ve\s+hit\s+your\s+(?:\w+\s+)?limit\b|you['’]?re\s+out\s+of\s+extra\s+usage\b",
    )
});
static EPOCH: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\busage\s+limit\s+reached\|([0-9]{9,11})\b"));
static RESET: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)\bresets?\s+(?:at\s+)?",
        r"(?:(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\s+([0-9]{1,2})(?:\s*,\s*|\s+at\s+)",
        r"|(sun|mon|tue|wed|thu|fri|sat)[a-z]*\s+)?",
        r"([0-9]{1,2})(?::([0-9]{2}))?\s*(am|pm)\b(?:\s*\(([^()\n]{1,64})\))?",
    ))
});

fn pattern(source: &str) -> Regex {
    Regex::new(&source.replace(r"\s", &format!("[{WHITESPACE_PATTERN}]")))
        .expect("static provider reset pattern")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetDate {
    MonthDay { month: i8, day: i8 },
    Weekday { sunday_index: i8 },
    Daily,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WallReset<'a> {
    pub date: ResetDate,
    pub hour: i8,
    pub minute: i8,
    pub zone: Option<&'a str>,
}

pub struct Reset<'a> {
    pub at: i64,
    pub matched: &'a [u16],
}

/// Find a Claude usage-limit notice with a readable reset. A readable TUI
/// notice takes precedence over raw API epochs. Within each form, the last
/// readable notice wins. The snippet points into the original UTF-16 capture.
pub fn detect_reset<'a>(
    clean: &'a [u16],
    now_ms: i64,
    mut resolve: impl FnMut(WallReset<'_>) -> Option<i64>,
) -> Option<Reset<'a>> {
    let text = String::from_utf16_lossy(clean);
    let horizon = now_ms.saturating_add(MAX_WAIT_MS);
    let mut cursor = SourceUnits::new(&text);
    let mut result = None;
    for found in LIMIT.find_iter(&text) {
        let start = cursor.advance_to(found.start());
        let view = &clean[start..];
        let window = String::from_utf16_lossy(&view[..view.len().min(RESET_WINDOW)]);
        if let Some(at) = wall_clock(&window).and_then(&mut resolve)
            && at <= horizon
        {
            result = Some(Reset {
                at,
                matched: trim(&view[..view.len().min(SNIPPET_LIMIT)]),
            });
        }
    }
    result.or_else(|| epoch_reset(clean, &text, horizon))
}

fn epoch_reset<'a>(clean: &'a [u16], text: &str, horizon: i64) -> Option<Reset<'a>> {
    let (at, span) = EPOCH
        .captures_iter(text)
        .filter_map(|capture| {
            let at = capture.get(1)?.as_str().parse::<i64>().ok()? * 1000;
            (at <= horizon).then_some((at, capture.get(0)?))
        })
        .last()?;
    let start = text[..span.start()].encode_utf16().count();
    let length = span.as_str().encode_utf16().count();
    Some(Reset {
        at,
        matched: &clean[start..start + length],
    })
}

struct SourceUnits<'a> {
    text: &'a str,
    byte: usize,
    unit: usize,
}

impl<'a> SourceUnits<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            byte: 0,
            unit: 0,
        }
    }

    fn advance_to(&mut self, byte: usize) -> usize {
        self.unit += self.text[self.byte..byte].encode_utf16().count();
        self.byte = byte;
        self.unit
    }
}

fn wall_clock(window: &str) -> Option<WallReset<'_>> {
    let fields = RESET.captures(window)?;
    let hour = fields.get(4)?.as_str().parse::<i8>().ok()?;
    let minute = fields
        .get(5)
        .map_or(Some(0), |value| value.as_str().parse().ok())?;
    if !(1..=12).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    let pm = fields.get(6)?.as_str().eq_ignore_ascii_case("pm");
    let zone = fields
        .get(7)
        .map(|value| value.as_str().trim_matches(js_space));
    Some(WallReset {
        date: reset_date(&fields)?,
        hour: hour % 12 + if pm { 12 } else { 0 },
        minute,
        zone,
    })
}

fn reset_date(fields: &Captures<'_>) -> Option<ResetDate> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    if let Some(month) = fields.get(1) {
        let day = fields.get(2)?.as_str().parse::<i8>().ok()?;
        return (1..=31).contains(&day).then_some(ResetDate::MonthDay {
            month: index(&MONTHS, month.as_str())? + 1,
            day,
        });
    }
    match fields.get(3) {
        Some(day) => Some(ResetDate::Weekday {
            sunday_index: index(&DAYS, day.as_str())?,
        }),
        None => Some(ResetDate::Daily),
    }
}

fn index(names: &[&str], value: &str) -> Option<i8> {
    names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(value))?
        .try_into()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_original_utf16_excerpt_and_tui_precedence() {
        let mut pane = "💡 Earlier: You've hit your limit · resets 8pm "
            .encode_utf16()
            .collect::<Vec<_>>();
        // The JavaScript excerpt ended inside this character and kept the high surrogate.
        let start = "💡 Earlier: ".encode_utf16().count();
        pane.resize(start + SNIPPET_LIMIT - 1, u16::from(b'x'));
        pane.extend("💡\nClaude AI usage limit reached|1797414000".encode_utf16());
        let reset = detect_reset(&pane, 1_797_411_000_000, |time| {
            assert_eq!(time.date, ResetDate::Daily);
            assert_eq!(time.hour, 20);
            Some(1_797_412_000_000)
        })
        .unwrap();
        assert_eq!(reset.at, 1_797_412_000_000);
        assert_eq!(reset.matched, &pane[start..start + SNIPPET_LIMIT]);
        let raw = detect_reset(&pane, 1_797_411_000_000, |_| None).unwrap();
        assert_eq!(raw.at, 1_797_414_000_000);
        assert_eq!(
            String::from_utf16(raw.matched).unwrap(),
            "usage limit reached|1797414000"
        );
    }

    #[test]
    fn requires_the_complete_reset_to_begin_within_160_utf16_units() {
        let start = "Limit\u{a0}reached";
        let notice = format!("{start}{} resets 8pm", "💡".repeat(75));
        let pane = notice.encode_utf16().collect::<Vec<_>>();
        assert!(detect_reset(&pane, 0, |_| Some(0)).is_none());
        let near = format!("{start}{} resets 8pm", "💡".repeat(60));
        assert!(detect_reset(&near.encode_utf16().collect::<Vec<_>>(), 0, |_| Some(0)).is_some());
    }
}
