//! Bounded provider screen evidence shared by the plan fallback and goal billing.
use crate::chat_message::{WHITESPACE_PATTERN, whitespace};
use regex_lite::Regex;
use std::sync::LazyLock;

const SCREEN_ROWS: usize = 15;

static LIMIT_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?:usage limit|rate limit(?:ed)?|limit reached|hit your (?:\w+ )?limit|out of extra usage|try again (?:in|at)|resets? (?:at|in|on)?[{WHITESPACE_PATTERN}]*\d|rate_limit_error|overloaded(?:_error)?|API Error:?[{WHITESPACE_PATTERN}]*(?:429|529))\b"
    ))
    .expect("static plan limit pattern")
});
static EXTRA_USAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bextra usage\b").expect("static extra usage pattern"));

pub struct Observation {
    pub rows: Vec<u16>,
    pub limit_words: bool,
    pub extra_usage: bool,
}

pub fn observe(screen: &[u16]) -> Observation {
    let rows = bottom_rows(screen);
    let text = String::from_utf16_lossy(&rows);
    Observation {
        limit_words: LIMIT_WORDS.is_match(&text),
        extra_usage: EXTRA_USAGE.is_match(&text),
        rows,
    }
}

pub fn bottom_rows(screen: &[u16]) -> Vec<u16> {
    let mut bottom: Vec<_> = screen
        .rsplit(|&unit| unit == u16::from(b'\n'))
        .filter_map(|row| {
            let end = row.iter().rposition(|&unit| !whitespace(unit))?;
            Some(&row[..=end])
        })
        .take(SCREEN_ROWS)
        .collect();
    bottom.reverse();
    bottom.join(&u16::from(b'\n'))
}

#[cfg(test)]
mod tests {
    use super::observe;

    #[test]
    fn reads_only_the_last_nonblank_rows_with_ecmascript_whitespace() {
        let screen = format!(
            "API Error: 529\n{}\n\u{feff}\n extra usage\u{a0}\r\n",
            "✅\n".repeat(14)
        );
        let result = observe(&screen.encode_utf16().collect::<Vec<_>>());
        assert!(!result.limit_words);
        assert!(result.extra_usage);
        assert_eq!(
            String::from_utf16(&result.rows).unwrap(),
            format!("{} extra usage", "✅\n".repeat(14))
        );
    }
}
