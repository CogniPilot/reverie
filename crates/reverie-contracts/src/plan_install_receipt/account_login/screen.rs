//! Read the structured facts from a stock provider's sign-in pane.
use crate::plan_install_receipt::Provider;
use regex_lite::Regex;
use reverie_core::chat_message::trim;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub url: Option<String>,
    pub code: Option<String>,
    pub needs_code: bool,
    pub exit_code: Option<u32>,
    pub error: Option<String>,
}

pub fn parse_screen(provider: Provider, text: &str, exit_code: Option<u32>) -> Screen {
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| expression(r"\x1b\[[0-9;?]*[A-Za-z]"));
    let text = ESCAPE.replace_all(text, "");
    let lines: Vec<_> = text
        .split('\n')
        .map(|line| line.trim_matches(is_space))
        .collect();
    Screen {
        url: provider_url(provider, &text),
        code: (provider == Provider::Openai)
            .then(|| device_code(&lines))
            .flatten(),
        needs_code: provider == Provider::Anthropic
            && exit_code.is_none()
            && lines
                .iter()
                .any(|line| line.to_ascii_lowercase().contains("paste code here")),
        exit_code,
        error: lines.iter().rev().find_map(|line| error(line)),
    }
}

fn provider_url(provider: Provider, text: &str) -> Option<String> {
    text.split(|character| is_space(character) || matches!(character, '"' | '\'' | '<' | '>'))
        .filter_map(|word| word.find("https://").map(|start| &word[start..]))
        .filter(|url| url.len() > "https://".len())
        .find(|url| match provider {
            Provider::Anthropic => url.contains("oauth/authorize"),
            Provider::Openai => url.starts_with("https://auth.openai.com/"),
        })
        .map(str::to_owned)
}

fn device_code(lines: &[&str]) -> Option<String> {
    static DEVICE: LazyLock<Regex> = LazyLock::new(|| expression(r"\A[A-Z0-9]{4}-[A-Z0-9]{4,6}\z"));
    lines
        .iter()
        .find(|line| DEVICE.is_match(line))
        .map(|line| (*line).to_owned())
}

fn error(line: &str) -> Option<String> {
    static ERROR: LazyLock<Regex> = LazyLock::new(|| {
        expression(r"(?i)\b(error|invalid|failed|failure|denied|declined|expired|cancel+ed)\b")
    });
    const PROMPT: &str = "paste code here if prompted >";
    let line = line.to_ascii_lowercase().rfind(PROMPT).map_or(line, |at| {
        line[at + PROMPT.len()..].trim_start_matches(is_space)
    });
    ERROR.is_match(line).then(|| {
        let mut remaining = 200;
        line.chars()
            .take_while(|character| {
                let units = character.len_utf16();
                if units > remaining {
                    return false;
                }
                remaining -= units;
                true
            })
            .collect()
    })
}

pub(super) fn is_space(character: char) -> bool {
    let mut units = [0; 2];
    trim(character.encode_utf16(&mut units)).is_empty()
}

fn expression(pattern: &str) -> Regex {
    Regex::new(pattern).expect("fixed sign-in screen pattern")
}
