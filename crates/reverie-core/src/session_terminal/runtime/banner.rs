//! Session-scoped CLI information observed on the Claude startup banner.
use crate::chat_message::{WHITESPACE_PATTERN, trim};
use regex_lite::{Match, Regex};
use std::sync::LazyLock;

use super::Runtime;

static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Claude Code v([0-9]+\.[0-9]+\.[0-9]+)").expect("CLI version pattern")
});
static LATEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"latest:[{WHITESPACE_PATTERN}]*([0-9]+\.[0-9]+\.[0-9]+)"
    ))
    .expect("CLI latest version pattern")
});
static MODELS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    ["Opus", "Sonnet", "Haiku"].map(|name| {
        Regex::new(&format!(
            r"({name} [0-9]+(?:\.[0-9]+)?)[{WHITESPACE_PATTERN}]*[·•][{WHITESPACE_PATTERN}]*([^\r\n\u{{2028}}\u{{2029}}]+?)(?:[{WHITESPACE_PATTERN}]*$|[{WHITESPACE_PATTERN}]+[~/])"
        )).expect("CLI account banner pattern")
    })
});

#[derive(Default)]
pub struct CliBanner {
    pub model: Vec<u16>,
    pub account_type: Vec<u16>,
    pub latest_version: Vec<u16>,
    complete: bool,
}

#[derive(Default)]
pub struct BannerChange {
    pub changed: bool,
    pub version_observed: bool,
}

impl Runtime {
    pub fn cli_banner(&self) -> &CliBanner {
        &self.banner
    }

    pub fn needs_cli_banner(&self) -> bool {
        !self.banner.complete
    }

    pub fn observe_cli_banner(&mut self, output: &[u16]) -> BannerChange {
        if !self.needs_cli_banner() {
            return BannerChange::default();
        }
        let rendered = String::from_utf16_lossy(output);
        if !["Claude", "current:", "Opus", "Sonnet"]
            .iter()
            .any(|needle| rendered.contains(needle))
        {
            return BannerChange::default();
        }

        let mut version_observed = false;
        if self.version().is_none()
            && let Some(version) = VERSION
                .captures(&rendered)
                .and_then(|capture| capture.get(1))
        {
            version_observed =
                self.observe_version(original_units(output, &rendered, version), None);
        }

        let observed_details = self.banner.observe_details(output, &rendered);
        self.banner.complete = self.version().is_some() && !self.banner.model.is_empty();
        BannerChange {
            changed: version_observed || observed_details,
            version_observed,
        }
    }
}

impl CliBanner {
    fn observe_details(&mut self, output: &[u16], rendered: &str) -> bool {
        let mut changed = false;
        if (self.model.is_empty() || self.account_type.is_empty())
            && let Some(capture) = MODELS.iter().find_map(|pattern| pattern.captures(rendered))
        {
            if self.model.is_empty()
                && let Some(model) = capture.get(1)
            {
                self.model = original_units(output, rendered, model);
                changed = true;
            }
            if self.account_type.is_empty()
                && let Some(account) = capture.get(2)
            {
                self.account_type = original_units(output, rendered, account);
                changed = true;
            }
        }
        if self.latest_version.is_empty()
            && let Some(latest) = LATEST.captures(rendered).and_then(|capture| capture.get(1))
        {
            self.latest_version = original_units(output, rendered, latest);
            changed = true;
        }
        changed
    }
}

// The lossy representation is used only for matching. A lone input surrogate
// and its replacement character both occupy one code unit.
fn original_units(output: &[u16], rendered: &str, capture: Match<'_>) -> Vec<u16> {
    let start = rendered[..capture.start()].encode_utf16().count();
    let end = start + capture.as_str().encode_utf16().count();
    trim(&output[start..end]).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    #[test]
    fn accepts_partial_banner_and_keeps_the_probe_first_writer() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        assert!(runtime.observe_version(units("2.1.80"), None));
        assert!(
            runtime
                .observe_cli_banner(&units("current: 2.1.60 latest: 2.1.90"))
                .changed
        );
        assert!(runtime.needs_cli_banner());
        let mut line = units("Claude Code v2.1.60\nOpus 5.6 · Claude ");
        line.extend([0xd800, b' ' as u16, b'~' as u16, b'/' as u16]);
        let change = runtime.observe_cli_banner(&line);
        assert!(change.changed);
        assert!(!change.version_observed);
        assert_eq!(runtime.version(), Some(units("2.1.80").as_slice()));
        assert_eq!(runtime.cli_banner().model, units("Opus 5.6"));
        assert_eq!(runtime.cli_banner().account_type.last(), Some(&0xd800));
        assert_eq!(runtime.cli_banner().latest_version, units("2.1.90"));
        assert!(!runtime.needs_cli_banner());
        assert!(
            !runtime
                .observe_cli_banner(&units("Sonnet 5.6 · Another"))
                .changed
        );
    }
}
