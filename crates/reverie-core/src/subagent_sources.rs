//! Source registration and read cursors for Claude transcript and metadata watches.
use std::collections::{HashMap, HashSet, hash_map::Entry};

type Text = Vec<u16>;

pub struct FileName {
    pub id: Text,
    pub metadata: bool,
}

pub fn file_name(name: &[u16]) -> Option<FileName> {
    const PREFIX: &[u16] = &[97, 103, 101, 110, 116, 45]; // agent-
    const META: &[u16] = &[46, 109, 101, 116, 97, 46, 106, 115, 111, 110]; // .meta.json
    const TRANSCRIPT: &[u16] = &[46, 106, 115, 111, 110, 108]; // .jsonl
    let body = name.strip_prefix(PREFIX)?;
    let (id, metadata) = if let Some(id) = body.strip_suffix(META) {
        (id, true)
    } else {
        (body.strip_suffix(TRANSCRIPT)?, false)
    };
    Some(FileName {
        id: id.to_vec(),
        metadata,
    })
}

pub struct Source {
    pub agent: Text,
    pub session: Text,
    pub generation: u32,
    position: Option<f64>,
}

impl Source {
    pub fn position(&self) -> f64 {
        self.position.unwrap_or_default()
    }
}

#[derive(Default)]
pub struct SubagentSources {
    directories: HashSet<Text>,
    sources: HashMap<Text, Source>,
    sequence: u32,
}

impl SubagentSources {
    pub fn watch(&mut self, directory: Text) -> bool {
        self.directories.insert(directory)
    }

    pub fn unwatch(&mut self, directory: &[u16]) {
        self.directories.remove(directory);
    }

    pub fn watched(&self) -> usize {
        self.directories.len()
    }

    pub fn registered_positions(&self) -> usize {
        self.sources
            .values()
            .filter(|source| source.position.is_some())
            .count()
    }

    pub fn source(&self, path: &[u16]) -> Option<&Source> {
        self.sources.get(path)
    }

    pub fn register(&mut self, path: Text, agent: Text, session: Text) -> Option<u32> {
        let Entry::Vacant(entry) = self.sources.entry(path) else {
            return None;
        };
        self.sequence = self.sequence.checked_add(1)?;
        entry.insert(Source {
            agent,
            session,
            generation: self.sequence,
            position: None,
        });
        Some(self.sequence)
    }

    pub fn advance(&mut self, path: &[u16], generation: u32, position: f64) -> bool {
        let Some(source) = self.sources.get_mut(path) else {
            return false;
        };
        if source.generation != generation {
            return false;
        }
        source.position = Some(source.position().max(position));
        true
    }

    pub fn remove(&mut self, path: &[u16]) {
        self.sources.remove(path);
    }

    pub fn clear(&mut self) {
        self.directories.clear();
        self.sources.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_reader_cannot_change_a_reopened_transcript() {
        let path: Vec<_> = "agent-a.jsonl".encode_utf16().collect();
        let id = file_name(&path).unwrap().id;
        let mut sources = SubagentSources::default();
        let first = sources.register(path.clone(), id.clone(), vec![]).unwrap();
        assert!(sources.advance(&path, first, 20.0));
        sources.clear();
        let second = sources.register(path.clone(), id, vec![]).unwrap();
        assert!(!sources.advance(&path, first, 30.0));
        assert!(sources.advance(&path, second, 10.0));
        assert!(sources.advance(&path, second, 5.0));
        assert_eq!(sources.source(&path).unwrap().position(), 10.0);
    }
}
