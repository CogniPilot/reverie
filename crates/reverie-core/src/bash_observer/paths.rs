//! Lexical file hints. This never resolves symlinks or opens a path.
use crate::chat_message::trim;
use std::cmp::Reverse;

const SLASH: u16 = b'/' as u16;

pub struct Paths {
    pub working: Vec<u16>,
    home: Vec<u16>,
}

impl Paths {
    pub fn new(working: Vec<u16>, home: Vec<u16>) -> Self {
        Self { working, home }
    }

    pub fn normalize(&self, path: &[u16]) -> Vec<u16> {
        if path.is_empty() {
            return Vec::new();
        }
        let trimmed = trim(path);
        let expanded = match trimmed {
            [0x7e] => self.home.clone(),
            [0x7e, SLASH, rest @ ..] => [&self.home, &[SLASH][..], rest].concat(),
            _ => trimmed.to_vec(),
        };
        let expanded = if expanded.first() == Some(&SLASH) {
            expanded
        } else {
            [&self.working, &[SLASH][..], &expanded].concat()
        };
        let mut parts = Vec::new();
        for part in expanded.split(|&unit| unit == SLASH) {
            match part {
                [0x2e, 0x2e] if parts.len() > 1 => {
                    parts.pop();
                }
                [] | [0x2e] | [0x2e, 0x2e] => {}
                _ => parts.push(part),
            }
        }
        let mut result = Vec::new();
        for part in parts {
            result.push(SLASH);
            result.extend(part);
        }
        if result.is_empty() {
            result.push(SLASH);
        }
        result
    }

    pub fn inside(&self, path: &[u16]) -> bool {
        inside(&self.working, &self.normalize(path))
    }

    pub fn equivalent(&self, left: &[u16], right: &[u16]) -> bool {
        let left = Candidate::new(self, left.to_vec());
        let right = Candidate::new(self, right.to_vec());
        left.equivalent(&right)
    }

    pub fn deduplicate(&self, hints: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
        if hints.len() <= 1 {
            return hints;
        }
        let mut candidates: Vec<_> = hints
            .into_iter()
            .map(|path| Candidate::new(self, path))
            .collect();
        candidates.sort_by_key(|path| (Reverse(path.inside), Reverse(path.hint.len())));
        let mut seen: Vec<Candidate> = Vec::new();
        for candidate in candidates {
            if !seen.iter().any(|before| candidate.equivalent(before)) {
                seen.push(candidate);
            }
        }
        seen.into_iter().map(|path| path.hint).collect()
    }
}

struct Candidate {
    hint: Vec<u16>,
    normalized: Vec<u16>,
    inside: bool,
    shallow: bool,
}

impl Candidate {
    fn new(policy: &Paths, hint: Vec<u16>) -> Self {
        let normalized = policy.normalize(&hint);
        let inside = inside(&policy.working, &normalized);
        let shallow = hint.first() == Some(&SLASH)
            && hint
                .split(|&unit| unit == SLASH)
                .filter(|part| !part.is_empty())
                .count()
                == 1;
        Self {
            hint,
            normalized,
            inside,
            shallow,
        }
    }

    fn equivalent(&self, other: &Self) -> bool {
        self.normalized == other.normalized
            || ((self.inside && other.shallow || self.shallow && other.inside)
                && name(&self.normalized) == name(&other.normalized))
    }
}

fn name(path: &[u16]) -> &[u16] {
    path.rsplit(|&unit| unit == SLASH)
        .next()
        .unwrap_or_default()
}

fn inside(working: &[u16], normalized: &[u16]) -> bool {
    normalized
        .strip_prefix(working)
        .is_some_and(|suffix| suffix.is_empty() || suffix.first() == Some(&SLASH))
}
