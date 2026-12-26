//! Recognize file-viewing lines in Claude terminal output.
use crate::chat_message::{WHITESPACE_PATTERN, trim};
use regex_lite::{Match, Regex};
use std::sync::LazyLock;

const VIEWERS: &str = "(?:tail|cat|head|less|grep|watch|multitail)";

struct Patterns {
    ansi: Regex,
    invocation: Regex,
    completion: Regex,
    viewer: Regex,
    follow: Regex,
    path: Regex,
    suggestion: Regex,
    mention: Regex,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    let space = format!("[{WHITESPACE_PATTERN}]");
    let word = format!("[^{WHITESPACE_PATTERN}]");
    let path_text = format!("[^{WHITESPACE_PATTERN}'\"<>|;&]");
    let path = format!(r"([/~]{path_text}+)");
    Patterns {
        ansi: pattern(r"\x1b(?:\[[0-9;?]*[A-Za-z]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[=>])"),
        invocation: pattern(&format!(
            r"(?:^|{space})●?{space}*Bash\(([^\r\n\u{{2028}}\u{{2029}}]+?)\)(?:{space}+timeout:{space}*([^\n]+))?"
        )),
        completion: pattern(&format!("(?:✓|✗){space}+Bash")),
        viewer: pattern(&format!("^{VIEWERS}{space}+")),
        follow: pattern(&format!("{space}(?:-[A-Za-z]*f[A-Za-z]*|--follow){space}")),
        path: pattern(&format!("(?:^|[{WHITESPACE_PATTERN}'\"=]){path}")),
        suggestion: pattern(&format!(
            "^{space}*{VIEWERS}{space}+(?:-{word}+{space}+)*{path}"
        )),
        mention: pattern(&format!(
            r"([/~]{path_text}*(?:\.log|\.txt|\.out|/log/{path_text}+))"
        )),
    }
});

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("fixed Bash observation pattern")
}

#[derive(Clone)]
pub(super) struct View {
    pub(super) command: Vec<u16>,
    pub(super) paths: Vec<Vec<u16>>,
    pub(super) timeout: Option<Vec<u16>>,
}

pub(super) enum Line {
    Ignore,
    Invocation(View),
    Completion,
    Suggestion(View),
    Mentions(Vec<Vec<u16>>),
}

pub(super) fn read(raw: &[u16], clean: bool, has_invocation: bool) -> Line {
    let clean_line;
    let units = if clean || !raw.contains(&0x1b) {
        raw
    } else {
        clean_line = strip_ansi(raw);
        &clean_line
    };
    let text = String::from_utf16_lossy(units);
    if let Some(captures) = PATTERNS.invocation.captures(&text) {
        let Some(command) = captures.get(1) else {
            return Line::Ignore;
        };
        if !PATTERNS.viewer.is_match(command.as_str())
            && !PATTERNS.follow.is_match(&format!(" {} ", command.as_str()))
        {
            return Line::Ignore;
        }
        return Line::Invocation(invocation(&text, units, command, captures.get(2)));
    }
    if has_invocation && PATTERNS.completion.is_match(&text) {
        return Line::Completion;
    }
    if let Some(path) = PATTERNS
        .suggestion
        .captures(&text)
        .and_then(|match_| match_.get(1))
    {
        return Line::Suggestion(View {
            command: trim(units).to_vec(),
            paths: vec![original(&text, units, path).to_vec()],
            timeout: None,
        });
    }
    let mentions = matches(&PATTERNS.mention, &text, units)
        .filter_map(trim_path)
        .filter(|path| !invalid_path(path))
        .map(<[u16]>::to_vec)
        .collect();
    Line::Mentions(mentions)
}

fn invocation(text: &str, units: &[u16], command: Match<'_>, timeout: Option<Match<'_>>) -> View {
    let command_units = original(text, units, command);
    let paths = matches(&PATTERNS.path, command.as_str(), command_units)
        .filter(|path| !invalid_path(path) && !path.windows(2).any(|pair| pair == [0x2f, 0x2d]))
        .filter_map(trim_path)
        .map(<[u16]>::to_vec)
        .collect();
    View {
        command: command_units.to_vec(),
        paths,
        timeout: timeout.map(|value| trim(original(text, units, value)).to_vec()),
    }
}

fn matches<'a>(
    pattern: &'a Regex,
    text: &'a str,
    units: &'a [u16],
) -> impl Iterator<Item = &'a [u16]> {
    let (mut byte, mut unit) = (0, 0);
    pattern.captures_iter(text).filter_map(move |found| {
        let path = found.get(1)?;
        let start = unit + text[byte..path.start()].encode_utf16().count();
        byte = path.end();
        unit = start + path.as_str().encode_utf16().count();
        Some(&units[start..unit])
    })
}

fn trim_path(units: &[u16]) -> Option<&[u16]> {
    let last = units
        .iter()
        .rposition(|&unit| !matches!(unit, 0x2c | 0x3b | 0x3a))?;
    Some(&units[..=last])
}

fn invalid_path(path: &[u16]) -> bool {
    const DEV_NULL: [u16; 9] = [47, 100, 101, 118, 47, 110, 117, 108, 108];
    matches!(path, [0x2f | 0x7e, 0x2d, ..]) || path.ends_with(&DEV_NULL)
}

fn strip_ansi(units: &[u16]) -> Vec<u16> {
    let text = String::from_utf16_lossy(units);
    let mut output = Vec::with_capacity(units.len());
    let mut unit_index = 0;
    let mut byte_index = 0;
    for escape in PATTERNS.ansi.find_iter(&text) {
        let start = unit_index + text[byte_index..escape.start()].encode_utf16().count();
        output.extend_from_slice(&units[unit_index..start]);
        unit_index = start + escape.as_str().encode_utf16().count();
        byte_index = escape.end();
    }
    output.extend_from_slice(&units[unit_index..]);
    output
}

// Lossy decoding replaces an isolated surrogate with one code unit. Each match
// therefore has the same UTF-16 offsets as the original line, including paths.
fn original<'a>(text: &str, units: &'a [u16], found: Match<'_>) -> &'a [u16] {
    let start = text[..found.start()].encode_utf16().count();
    &units[start..start + found.as_str().encode_utf16().count()]
}
