//! Assemble the bounded Office goal and resume prompts from ordered Board assignments.
use crate::{chat_message::whitespace, diagnostic_text::redact};
use std::sync::LazyLock;

pub const MAX_GOAL_UNITS: usize = 600;
const MAX_TITLE_UNITS: usize = 80;
const LIST: &str = "reverie board show --mine --status doing,todo";
const INTRO: &str = "Continue your Board work. Close only verified completions (reverie board issue move <id> done). ";
const STOP: &str = " Follow coordinator order. Skip wait:* cards. If a card is blocked, needs the owner or awaits review, merge or capacity, leave it open and continue the next permitted independent task. Stop if none remains. Report the dependency once (reverie agent chat say --room reverie).";
const CLEAR: &str = "/goal clear";
static RESUME: LazyLock<String> =
    LazyLock::new(|| format!("Reverie: your goal is still set. Check your Board ({LIST}).{STOP}"));

pub struct Card<'a> {
    pub id: &'a [u16],
    pub title: &'a [u16],
    pub status: &'a str,
}

pub struct Prompt<'a> {
    pub text: Vec<u16>,
    pub items: Vec<&'a [u16]>,
    pub total: usize,
    pub key: Vec<u16>,
}

/// The installed worker's assignment command. The body is literal text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitialGoal<'a>(&'a str);

impl<'a> InitialGoal<'a> {
    pub fn parse(command: &'a str) -> Option<Self> {
        let text = command.strip_prefix("/goal ")?;
        let assignments = text.strip_prefix(INTRO)?.strip_suffix(STOP)?;
        (!assignments.is_empty()
            && text.encode_utf16().take(MAX_GOAL_UNITS + 1).count() <= MAX_GOAL_UNITS
            && !text
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')))
        .then_some(Self(command))
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

/// The boxed worker accepts only these Office goal commands.
#[derive(Clone, Copy)]
pub enum GoalInput<'a> {
    Start {
        prompt: InitialGoal<'a>,
        allow_extra: bool,
    },
    Replace {
        prompt: InitialGoal<'a>,
        allow_extra: bool,
        started_at: u64,
    },
    Resume {
        allow_extra: bool,
        started_at: u64,
    },
    Clear {
        started_at: u64,
    },
}

impl<'a> GoalInput<'a> {
    pub fn parse(
        line: &'a str,
        allow_extra: bool,
        clear_at: Option<u64>,
        replace_at: Option<u64>,
        resume_at: Option<u64>,
    ) -> Option<Self> {
        match (clear_at, replace_at, resume_at) {
            (Some(started_at), None, None) if line == CLEAR && !allow_extra && started_at > 0 => {
                Some(Self::Clear { started_at })
            }
            (None, Some(started_at), None) if started_at > 0 => Some(Self::Replace {
                prompt: InitialGoal::parse(line)?,
                allow_extra,
                started_at,
            }),
            (None, None, Some(started_at)) if line == RESUME.as_str() && started_at > 0 => {
                Some(Self::Resume {
                    allow_extra,
                    started_at,
                })
            }
            (None, None, None) => Some(Self::Start {
                prompt: InitialGoal::parse(line)?,
                allow_extra,
            }),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'a str {
        match self {
            Self::Start { prompt, .. } | Self::Replace { prompt, .. } => prompt.as_str(),
            Self::Resume { .. } => RESUME.as_str(),
            Self::Clear { .. } => CLEAR,
        }
    }
}

pub fn assemble<'a>(open: &[Card<'a>]) -> Option<Prompt<'a>> {
    if open.is_empty() {
        return None;
    }
    let budget = MAX_GOAL_UNITS - STOP.len();
    let total = open.len();
    let mut text: Vec<u16> = INTRO.encode_utf16().collect();
    let mut items = Vec::new();
    let mut tail = String::new();
    for (index, card) in open.iter().enumerate() {
        let item = name(card);
        let ending = end_of_list(total - index - 1);
        if index > 0 {
            if text.len() + 2 + item.len() + ending.len() > budget {
                break;
            }
            text.extend("; ".encode_utf16());
        }
        text.extend(item);
        items.push(card.id);
        tail = ending;
    }
    text.extend(tail.encode_utf16());
    if text.len() > budget {
        text.truncate(budget - 1);
        text.push(0x2026);
    }
    text.extend(STOP.encode_utf16());
    Some(Prompt {
        text,
        items,
        total,
        key: assignment_key(open),
    })
}

fn end_of_list(unnamed: usize) -> String {
    if unnamed == 0 {
        ".".into()
    } else {
        format!("; and {unnamed} more ({LIST}).")
    }
}

fn name(card: &Card<'_>) -> Vec<u16> {
    let mut name = card.id.to_vec();
    name.extend(" \"".encode_utf16());
    let mut space = false;
    for unit in redact(card.title, MAX_TITLE_UNITS) {
        let white = whitespace(unit);
        if !white || !space {
            name.push(match unit {
                0x22 | 0x201c | 0x201d => u16::from(b'\''),
                _ if white => u16::from(b' '),
                _ => unit,
            });
        }
        space = white;
    }
    name.push(u16::from(b'"'));
    if card.status == "doing" {
        name.extend(" (doing)".encode_utf16());
    }
    name
}

fn assignment_key(open: &[Card<'_>]) -> Vec<u16> {
    let mut keys: Vec<Vec<u16>> = open
        .iter()
        .map(|card| {
            let mut key = card.id.to_vec();
            key.push(u16::from(b':'));
            key.extend(card.status.encode_utf16());
            key
        })
        .collect();
    keys.sort_unstable();
    keys.join(&u16::from(b','))
}

pub fn resume_line() -> String {
    RESUME.as_str().to_owned()
}

#[cfg(test)]
mod initial_tests {
    use super::*;

    #[test]
    fn accepts_shared_board_rendering_with_literal_title_punctuation() {
        let id: Vec<_> = "i-14".encode_utf16().collect();
        let title: Vec<_> = "Café's quote; #{} \"draft\"".encode_utf16().collect();
        let draft = assemble(&[Card {
            id: &id,
            title: &title,
            status: "doing",
        }])
        .unwrap()
        .text;
        let command = format!("/goal {}", String::from_utf16(&draft).unwrap());
        assert_eq!(InitialGoal::parse(&command).unwrap().as_str(), command);
        assert!(InitialGoal::parse("/goal clear").is_none());
        assert!(InitialGoal::parse(&command.replace("Café", "line\nnew")).is_none());
        assert!(InitialGoal::parse(&format!("{command}\n/clear")).is_none());
        assert!(GoalInput::parse("/goal clear", false, None, None, None).is_none());
        assert!(GoalInput::parse("/goal clear", false, Some(42), None, None).is_some());
        assert!(GoalInput::parse("/goal clear", true, Some(42), None, None).is_none());
        assert!(GoalInput::parse(&command, false, Some(42), None, None).is_none());
        assert!(GoalInput::parse(&command, false, None, Some(42), None).is_some());
        assert!(GoalInput::parse(&command, false, Some(42), Some(42), None).is_none());
        assert!(GoalInput::parse("/goal clear", false, None, Some(42), None).is_none());
        assert!(GoalInput::parse(&resume_line(), false, None, None, Some(42)).is_some());
        assert!(GoalInput::parse("Resume", false, None, None, Some(42)).is_none());
    }
}
