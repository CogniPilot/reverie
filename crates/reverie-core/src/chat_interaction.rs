//! Poll and message interaction rules, independent of transport and storage.
use crate::chat_message::{trim, whitespace};
use std::collections::HashSet;

pub const MAX_PINS: usize = 10;
pub const MAX_REACTION_KINDS: usize = 20;
pub const MAX_POLL_OPTIONS: usize = 10;
pub const MAX_POLL_QUESTION: usize = 300;
pub const MAX_POLL_LABEL: usize = 100;

#[derive(Debug, PartialEq)]
pub enum Refusal {
    MissingQuestion,
    LongQuestion,
    OptionCount,
    OptionLength,
    DuplicateOptions,
    PastDeadline,
    UnknownOption(Vec<u16>),
    ClosedPoll,
    SingleChoice,
    ReactionLimit,
    PinLimit,
    SystemPin,
}

pub struct PollInput<'a> {
    pub question: &'a [u16],
    pub labels: &'a [&'a [u16]],
    pub expires: Option<f64>,
    pub recommended: Option<&'a [u16]>,
    pub now: f64,
}

pub struct Draft {
    pub question: Vec<u16>,
    pub options: Vec<OptionLabel>,
    pub recommended: Option<Vec<u16>>,
}

pub struct OptionLabel {
    pub id: Vec<u16>,
    pub label: Vec<u16>,
}

pub fn draft(input: PollInput<'_>) -> Result<Draft, Refusal> {
    let question = collapse(input.question);
    if question.is_empty() {
        return Err(Refusal::MissingQuestion);
    }
    if question.len() > MAX_POLL_QUESTION {
        return Err(Refusal::LongQuestion);
    }
    let options = poll_options(input.labels)?;
    if input.expires.is_some_and(|expiry| expiry <= input.now) {
        return Err(Refusal::PastDeadline);
    }
    let recommended = input
        .recommended
        .map(trim)
        .filter(|token| !token.is_empty())
        .map(|token| resolve(&options, token).map(<[u16]>::to_vec))
        .transpose()?;
    Ok(Draft {
        question,
        options,
        recommended,
    })
}

fn poll_options(labels: &[&[u16]]) -> Result<Vec<OptionLabel>, Refusal> {
    if !(2..=MAX_POLL_OPTIONS).contains(&labels.len()) {
        return Err(Refusal::OptionCount);
    }
    let labels: Vec<_> = labels.iter().map(|label| collapse(label)).collect();
    if labels
        .iter()
        .any(|label| !(1..=MAX_POLL_LABEL).contains(&label.len()))
    {
        return Err(Refusal::OptionLength);
    }
    let mut unique = HashSet::new();
    if labels.iter().any(|label| !unique.insert(lowercase(label))) {
        return Err(Refusal::DuplicateOptions);
    }
    Ok(labels
        .into_iter()
        .enumerate()
        .map(|(i, label)| OptionLabel {
            id: format!("o{}", i + 1).encode_utf16().collect(),
            label,
        })
        .collect())
}

pub fn poll_open(closed: bool, expires: Option<f64>, now: f64) -> bool {
    !closed && !expires.is_some_and(|expiry| now >= expiry)
}

pub fn choices<'a>(
    options: &'a [OptionLabel],
    tokens: &[&[u16]],
    open: bool,
    multi: bool,
) -> Result<Vec<&'a [u16]>, Refusal> {
    let mut unique = HashSet::new();
    let selected: Vec<_> = tokens
        .iter()
        .map(|token| resolve(options, token))
        .collect::<Result<_, _>>()?;
    if !open {
        return Err(Refusal::ClosedPoll);
    }
    let selected: Vec<_> = selected
        .into_iter()
        .filter(|id| unique.insert(*id))
        .collect();
    if !multi && selected.len() > 1 {
        return Err(Refusal::SingleChoice);
    }
    Ok(selected)
}

fn resolve<'a>(options: &'a [OptionLabel], raw: &[u16]) -> Result<&'a [u16], Refusal> {
    let token = trim(raw);
    let hit = options
        .iter()
        .find(|option| option.id == token)
        .or_else(|| numbered(options, token))
        .or_else(|| {
            let folded = lowercase(token);
            options
                .iter()
                .find(|option| lowercase(&option.label) == folded)
        });
    hit.map(|option| option.id.as_slice())
        .ok_or_else(|| Refusal::UnknownOption(token[..token.len().min(40)].to_vec()))
}

fn numbered<'a>(options: &'a [OptionLabel], token: &[u16]) -> Option<&'a OptionLabel> {
    if !(1..=2).contains(&token.len()) || !token.iter().all(|&digit| (48..=57).contains(&digit)) {
        return None;
    }
    let position = token.iter().fold(0, |position, &digit| {
        position * 10 + usize::from(digit - 48)
    });
    options.get(position.checked_sub(1)?)
}

fn collapse(input: &[u16]) -> Vec<u16> {
    input
        .split(|&unit| whitespace(unit))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(&32)
}

fn lowercase(input: &[u16]) -> Vec<u16> {
    let mut result = Vec::new();
    let mut valid = String::new();
    for decoded in char::decode_utf16(input.iter().copied()) {
        match decoded {
            Ok(character) => valid.push(character),
            Err(surrogate) => {
                result.extend(valid.to_lowercase().encode_utf16());
                valid.clear();
                result.push(surrogate.unpaired_surrogate());
            }
        }
    }
    result.extend(valid.to_lowercase().encode_utf16());
    result
}

pub enum Reaction<'a> {
    Unchanged,
    Remove,
    Keep(Vec<&'a [u16]>),
}

pub fn reaction<'a>(
    existing: Option<&[&'a [u16]]>,
    who: &'a [u16],
    on: Option<bool>,
    kinds: usize,
) -> Result<Reaction<'a>, Refusal> {
    let list = existing.unwrap_or_default();
    let has = list.contains(&who);
    match (on.unwrap_or(!has), has) {
        (true, false) if existing.is_none() && kinds >= MAX_REACTION_KINDS => {
            Err(Refusal::ReactionLimit)
        }
        (true, false) => Ok(Reaction::Keep(list.iter().copied().chain([who]).collect())),
        (false, true) => {
            let rest: Vec<_> = list.iter().copied().filter(|actor| *actor != who).collect();
            Ok(if rest.is_empty() {
                Reaction::Remove
            } else {
                Reaction::Keep(rest)
            })
        }
        _ => Ok(Reaction::Unchanged),
    }
}

pub fn pin_change(current: bool, on: bool, system: bool, count: usize) -> Result<bool, Refusal> {
    if on == current {
        return Ok(false);
    }
    if on && system {
        return Err(Refusal::SystemPin);
    }
    if on && count >= MAX_PINS {
        return Err(Refusal::PinLimit);
    }
    Ok(true)
}

pub fn ordered_pins(times: &[Option<f64>]) -> Vec<usize> {
    let mut pins: Vec<_> = times
        .iter()
        .enumerate()
        .filter_map(|(index, at)| at.map(|at| (index, if at.is_nan() { 0.0 } else { at + 0.0 })))
        .collect();
    pins.sort_by(|(_, a), (_, b)| b.total_cmp(a));
    pins.into_iter().map(|(index, _)| index).collect()
}
