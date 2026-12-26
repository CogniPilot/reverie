use super::points;
use crate::chat_message::{trim, whitespace};

const MAX_TITLE_POINTS: usize = 72;
const MIN_SENTENCE_POINTS: usize = 8;
const ELLIPSIS: u16 = 0x2026;

/// Derive a tab title from the first meaningful sentence of a submitted prompt.
pub fn derive(prompt: &[u16]) -> Option<Vec<u16>> {
    let normalized = normalize(prompt);
    if normalized.is_empty() || normalized.starts_with(&[0x21]) || slash_command(&normalized) {
        return None;
    }
    let sentence = first_sentence(&normalized);
    let mut code_points = points(sentence);
    let prefix: usize = code_points
        .by_ref()
        .take(MAX_TITLE_POINTS - 1)
        .map(<[u16]>::len)
        .sum();
    if code_points.nth(1).is_some() {
        Some(with_ellipsis(&sentence[..prefix]))
    } else {
        Some(sentence.to_vec())
    }
}

pub(crate) fn compose(name: &[u16], title: &[u16], max_units: usize) -> Vec<u16> {
    let prefix = trim(name);
    if prefix.is_empty() {
        return fit(title, max_units);
    }
    let mut name = prefix.to_vec();
    let room = max_units.saturating_sub(prefix.len()).saturating_sub(2);
    if room > 0 {
        name.extend_from_slice(&[0x3a, 0x20]);
        name.extend(fit(title, room));
    }
    name
}

fn fit(title: &[u16], max_units: usize) -> Vec<u16> {
    if title.len() <= max_units {
        return title.to_vec();
    }
    if max_units == 0 {
        return Vec::new();
    }
    let mut end = 0;
    for point in points(title) {
        if end + point.len() >= max_units {
            break;
        }
        end += point.len();
    }
    with_ellipsis(&title[..end])
}

fn with_ellipsis(text: &[u16]) -> Vec<u16> {
    let boundary = text
        .iter()
        .rposition(|&unit| unit == 0x20)
        .filter(|&space| space >= text.len() / 2)
        .unwrap_or(text.len());
    let kept = &text[..boundary];
    let end = kept
        .iter()
        .rposition(|&unit| !whitespace(unit))
        .map_or(0, |last| last + 1);
    let mut result = kept[..end].to_vec();
    result.push(ELLIPSIS);
    result
}

fn first_sentence(text: &[u16]) -> &[u16] {
    let mut end = 0;
    for (index, point) in points(text).enumerate() {
        end += point.len();
        if index + 1 >= MIN_SENTENCE_POINTS
            && matches!(point, [0x2e | 0x21 | 0x3f | 0x3002 | 0xff01 | 0xff1f])
            && text.get(end).is_none_or(|&unit| whitespace(unit))
        {
            break;
        }
    }
    let end = text[..end]
        .iter()
        .rposition(|unit| !matches!(unit, 0x2e | 0x3002))
        .map_or(0, |last| last + 1);
    &text[..end]
}

fn slash_command(text: &[u16]) -> bool {
    let [0x2f, 0x41..=0x5a | 0x61..=0x7a, rest @ ..] = text else {
        return false;
    };
    rest.iter()
        .find(|unit| !matches!(unit, 0x41..=0x5a | 0x61..=0x7a | 0x30..=0x39 | 0x5f | 0x3a | 0x2d))
        .is_none_or(|&unit| whitespace(unit))
}

fn normalize(mut text: &[u16]) -> Vec<u16> {
    let mut normalized = Vec::new();
    let mut separator = false;
    while let Some((&unit, tail)) = text.split_first() {
        if let Some(rest) = after_csi(text) {
            text = rest;
            continue;
        }
        text = tail;
        if matches!(unit, 0x00..=0x1f | 0x7f) || whitespace(unit) {
            separator = !normalized.is_empty();
            continue;
        }
        if std::mem::take(&mut separator) {
            normalized.push(0x20);
        }
        normalized.push(unit);
    }
    normalized
}

fn after_csi(text: &[u16]) -> Option<&[u16]> {
    let mut rest = text.strip_prefix(&[0x1b, 0x5b])?;
    while matches!(rest, [0x30..=0x3f, ..]) {
        rest = &rest[1..];
    }
    while matches!(rest, [0x20..=0x2f, ..]) {
        rest = &rest[1..];
    }
    match rest {
        [0x40..=0x7e, tail @ ..] => Some(tail),
        _ => None,
    }
}
