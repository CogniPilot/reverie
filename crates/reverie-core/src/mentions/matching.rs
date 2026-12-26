//! Match the console's existing non-Unicode JavaScript regular expressions.
use memchr::{memchr_iter, memchr2_iter};

const HOLD_TERMS: &[(u8, &[&[u8]])] = &[
    (b'h', &[b"hold", b"holds", b"holding"]),
    (b'b', &[b"blocker", b"blocked"]),
    (b'd', &[b"do not merge", b"don't merge"]),
    (b'n', &[b"no-go", b"no go"]),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Mention,
    Addressed,
    Everyone,
    Hold,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mention => "mention",
            Self::Addressed => "addressed",
            Self::Everyone => "everyone",
            Self::Hold => "hold",
        }
    }
}

pub struct MessageFacts<'a> {
    pub text: MessageText<'a>,
    pub own: bool,
    pub deleted: bool,
    pub addressed: bool,
}

#[derive(Clone, Copy)]
pub enum MessageText<'a> {
    Utf8(&'a str),
    Utf16(&'a [u16]),
}

pub struct Matcher {
    name: Vec<u16>,
    holds: bool,
}

impl Matcher {
    pub fn new(name: &[u16], holds: bool) -> Self {
        let name = if name.iter().copied().all(js_space) {
            Vec::new()
        } else {
            name.iter().copied().map(canonical).collect()
        };
        Self { name, holds }
    }

    pub fn reasons(&self, facts: MessageFacts<'_>) -> Vec<Reason> {
        if facts.own || facts.deleted {
            return Vec::new();
        }
        [
            (self.mentions(facts.text), Reason::Mention),
            (facts.addressed, Reason::Addressed),
            (facts.text.mentions_everyone(), Reason::Everyone),
            (self.holds && facts.text.holds(), Reason::Hold),
        ]
        .into_iter()
        .filter_map(|(matches, reason)| matches.then_some(reason))
        .collect()
    }

    pub fn mentions(&self, text: MessageText<'_>) -> bool {
        !self.name.is_empty() && text.mentions(&self.name)
    }
}

fn js_space(unit: u16) -> bool {
    matches!(unit, 0x09..=0x0d | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028..=0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}

fn canonical(unit: u16) -> u16 {
    if let Ok(ascii @ 0..=127) = u8::try_from(unit) {
        return u16::from(ascii.to_ascii_uppercase());
    }
    let Some(character) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let mut uppercase = character.to_uppercase();
    let first = uppercase.next().unwrap_or(character);
    if first.is_ascii() || first.len_utf16() != 1 || uppercase.next().is_some() {
        unit
    } else {
        first as u16
    }
}

fn word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|ascii| ascii.is_ascii_alphanumeric() || ascii == b'_')
}

fn previous<T: Copy>(text: &[T], index: usize) -> Option<T> {
    index.checked_sub(1).map(|before| text[before])
}

impl MessageText<'_> {
    pub(crate) fn mentions_everyone(self) -> bool {
        self.mentions(&(*b"EVERYONE").map(u16::from))
    }

    fn mentions(self, name: &[u16]) -> bool {
        match self {
            Self::Utf8(text) => memchr_iter(b'@', text.as_bytes()).any(|at| {
                mention_at(
                    previous(text.as_bytes(), at).map(u16::from),
                    text[at + 1..].encode_utf16(),
                    name,
                )
            }),
            Self::Utf16(text) => text.iter().copied().enumerate().any(|(at, unit)| {
                unit == u16::from(b'@')
                    && mention_at(previous(text, at), text[at + 1..].iter().copied(), name)
            }),
        }
    }

    fn holds(self) -> bool {
        match self {
            Self::Utf8(text) => HOLD_TERMS.iter().copied().any(|(initial, terms)| {
                memchr2_iter(initial, initial.to_ascii_uppercase(), text.as_bytes()).any(|start| {
                    hold_at(
                        previous(text.as_bytes(), start).map(u16::from),
                        text[start..].encode_utf16(),
                        terms,
                    )
                })
            }),
            Self::Utf16(text) => text.iter().copied().enumerate().any(|(start, unit)| {
                hold_at(
                    previous(text, start),
                    text[start..].iter().copied(),
                    hold_terms(unit),
                )
            }),
        }
    }
}

fn mention_at(left: Option<u16>, mut tail: impl Iterator<Item = u16>, name: &[u16]) -> bool {
    !left.is_some_and(|left| left == u16::from(b'@') || word(left))
        && name
            .iter()
            .all(|expected| tail.next().map(canonical) == Some(*expected))
        && !tail
            .next()
            .is_some_and(|right| right == u16::from(b'-') || word(right))
}

fn hold_at(left: Option<u16>, tail: impl Iterator<Item = u16> + Clone, terms: &[&[u8]]) -> bool {
    !left.is_some_and(word) && terms.iter().any(|term| hold_term(tail.clone(), term))
}

fn hold_terms(unit: u16) -> &'static [&'static [u8]] {
    let ascii = u8::try_from(unit).unwrap_or_default();
    HOLD_TERMS
        .iter()
        .find(|(initial, _)| initial.eq_ignore_ascii_case(&ascii))
        .map_or(&[], |(_, terms)| terms)
}

fn hold_term(mut tail: impl Iterator<Item = u16>, term: &[u8]) -> bool {
    term.iter().all(|expected| {
        tail.next()
            .and_then(|unit| u8::try_from(unit).ok())
            .is_some_and(|unit| unit.eq_ignore_ascii_case(expected))
    }) && !tail.next().is_some_and(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_literal_names_with_the_original_word_and_case_boundaries() {
        let name = "Éva+Ops".encode_utf16().map(canonical).collect::<Vec<_>>();
        for text in ["@éVA+OPS!", "é@éva+ops", "(@Éva+Ops)"] {
            assert!(MessageText::Utf8(text).mentions(&name));
            assert!(MessageText::Utf16(&text.encode_utf16().collect::<Vec<_>>()).mentions(&name));
        }
        for text in ["a@Éva+Ops", "@@Éva+Ops", "@Éva+Ops-east", "@Éva+Ops2"] {
            assert!(!MessageText::Utf8(text).mentions(&name));
            assert!(!MessageText::Utf16(&text.encode_utf16().collect::<Vec<_>>()).mentions(&name));
        }
        assert_eq!(canonical(0x017f), 0x017f); // Non-ASCII long s does not match ASCII S.
        assert_eq!(canonical(0xd800), 0xd800); // A lone surrogate is kept literally.
    }

    #[test]
    fn reports_reasons_in_order_and_suppresses_own_and_deleted_messages() {
        let matcher = Matcher::new(&"Kaï".encode_utf16().collect::<Vec<_>>(), true);
        let text = MessageText::Utf8("@KAÏ @everyone: NO-GO");
        assert_eq!(
            matcher.reasons(MessageFacts {
                text,
                own: false,
                deleted: false,
                addressed: true
            }),
            [
                Reason::Mention,
                Reason::Addressed,
                Reason::Everyone,
                Reason::Hold
            ],
        );
        for (own, deleted) in [(true, false), (false, true)] {
            assert!(
                matcher
                    .reasons(MessageFacts {
                        text,
                        own,
                        deleted,
                        addressed: true
                    })
                    .is_empty()
            );
        }
        assert!(!MessageText::Utf8("unblocked household no-goes").holds());
    }
}
