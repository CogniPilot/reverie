//! Source registration, read cursors and tool result custody for Claude transcripts.
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::sync::Arc;

mod liveness;
mod roster;
mod stop;
pub use liveness::{FileCheck, ProcessCheck};
pub use roster::{AgentRegistration, AgentRow, AgentStatus, RegisteredAgent};
pub use stop::AgentStop;

type Text = Vec<u16>;
const TOOL_CALL_LIMIT: usize = 100;
const TOOL_CALL_TTL_MS: f64 = 300_000.0;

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
    read: Option<PendingRead>,
    tool_calls: IndexMap<Text, PendingToolCall>,
}

pub struct ReadClaim {
    pub position: f64,
    subject: Arc<Reader>,
}

struct Reader {
    path: Text,
    generation: u32,
}

struct PendingRead {
    subject: Arc<Reader>,
    again: bool,
}

impl ReadClaim {
    pub fn path(&self) -> &[u16] {
        &self.subject.path
    }

    /// Generations can coincide in two independent watchers. A read belongs to
    /// the exact registration that admitted it, through its original EOF.
    pub fn current<'a>(&self, sources: &'a SubagentSources) -> Option<&'a Source> {
        let source = sources.source(self.path())?;
        let pending = source.read.as_ref()?;
        Arc::ptr_eq(&pending.subject, &self.subject).then_some(source)
    }

    pub fn finish(&self, sources: &mut SubagentSources, position: Option<f64>) -> Option<bool> {
        let source = sources.current_mut(self.path(), self.subject.generation)?;
        if !Arc::ptr_eq(&source.read.as_ref()?.subject, &self.subject) {
            return None;
        }
        let read = source.read.take()?;
        if let Some(position) =
            position.filter(|value| value.is_finite() && *value >= 0.0 && value.fract() == 0.0)
        {
            source.position = Some(source.position().max(position));
        }
        Some(read.again)
    }
}

struct PendingToolCall {
    name: Text,
    observed_at: f64,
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
    agents: IndexMap<Text, AgentRow>,
    stops: HashMap<Text, std::sync::Weak<()>>,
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
            read: None,
            tool_calls: IndexMap::new(),
        });
        Some(self.sequence)
    }

    pub fn begin_read(&mut self, path: &[u16], generation: u32) -> Option<ReadClaim> {
        let source = self.current_mut(path, generation)?;
        if let Some(read) = &mut source.read {
            read.again = true;
            return None;
        }
        let subject = Arc::new(Reader {
            path: path.to_vec(),
            generation,
        });
        source.read = Some(PendingRead {
            subject: Arc::clone(&subject),
            again: false,
        });
        let position = source.position();
        self.notice_change(path);
        Some(ReadClaim { position, subject })
    }

    pub fn record_tool_call(
        &mut self,
        path: &[u16],
        generation: u32,
        id: Text,
        name: Text,
        observed_at: f64,
    ) {
        if let Some(source) = self.current_mut(path, generation) {
            // Reusing an id refreshes its position without evicting a different call.
            source.tool_calls.shift_remove(&id);
            if source.tool_calls.len() >= TOOL_CALL_LIMIT {
                source.tool_calls.shift_remove_index(0);
            }
            source
                .tool_calls
                .insert(id, PendingToolCall { name, observed_at });
        }
    }

    pub fn take_tool_call(&mut self, path: &[u16], generation: u32, id: &[u16]) -> Option<Text> {
        let source = self.current_mut(path, generation)?;
        source.tool_calls.shift_remove(id).map(|call| call.name)
    }

    pub fn clear_tool_calls(&mut self, path: &[u16], generation: u32) {
        if let Some(source) = self.current_mut(path, generation) {
            source.tool_calls.clear();
        }
    }

    pub fn expire_tool_calls(&mut self, now: f64) {
        for source in self.sources.values_mut() {
            source
                .tool_calls
                .retain(|_, call| now - call.observed_at <= TOOL_CALL_TTL_MS);
        }
    }

    pub fn pending_tool_calls(&self) -> usize {
        self.sources
            .values()
            .map(|source| source.tool_calls.len())
            .sum()
    }

    fn current_mut(&mut self, path: &[u16], generation: u32) -> Option<&mut Source> {
        self.sources
            .get_mut(path)
            .filter(|source| source.generation == generation)
    }

    pub fn remove(&mut self, path: &[u16]) {
        self.sources.remove(path);
    }

    pub fn clear(&mut self) {
        self.directories.clear();
        self.sources.clear();
        self.agents.clear();
        self.stops.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_is_bound_to_one_pending_reader_in_one_watcher() {
        let mut original = SubagentSources::default();
        let mut other = SubagentSources::default();
        let path = vec![1];
        let open = |s: &mut SubagentSources| {
            let generation = s.register(path.clone(), vec![2], vec![3]).unwrap();
            s.begin_read(&path, generation).unwrap()
        };
        let read = open(&mut original);
        let second = open(&mut other);
        assert_eq!(read.subject.generation, second.subject.generation);
        assert!(read.current(&other).is_none());
        assert_eq!(read.finish(&mut other, Some(15.0)), None);
        assert_eq!(second.finish(&mut other, Some(1.0)), Some(false));
        assert!(read.current(&original).is_some());
        assert_eq!(read.finish(&mut original, Some(7.0)), Some(false));
        assert!(read.current(&original).is_none());
        let next = original.begin_read(&path, read.subject.generation).unwrap();
        assert_eq!(next.position, 7.0);
        assert!(read.current(&original).is_none());
        original.clear();
        assert!(next.current(&original).is_none());
    }

    #[test]
    fn a_repeated_tool_id_at_capacity_does_not_displace_an_unrelated_call() {
        let mut sources = SubagentSources::default();
        let generation = sources.register(vec![1], vec![2], vec![3]).unwrap();
        for id in 0..TOOL_CALL_LIMIT as u16 {
            sources.record_tool_call(&[1], generation, vec![id], vec![id], 1.0);
        }
        sources.record_tool_call(&[1], generation, vec![2], vec![4], 2.0);
        assert_eq!(sources.pending_tool_calls(), TOOL_CALL_LIMIT);
        assert_eq!(
            sources.take_tool_call(&[1], generation, &[0]),
            Some(vec![0])
        );
        assert_eq!(
            sources.take_tool_call(&[1], generation, &[2]),
            Some(vec![4])
        );
    }

    #[test]
    fn a_late_reader_cannot_change_a_reopened_transcript() {
        let path: Vec<_> = "agent-a.jsonl".encode_utf16().collect();
        let id = file_name(&path).unwrap().id;
        let mut sources = SubagentSources::default();
        let first = sources.register(path.clone(), id.clone(), vec![]).unwrap();
        let old = sources.begin_read(&path, first).unwrap();
        assert!(sources.begin_read(&path, first).is_none());
        sources.clear();
        let second = sources.register(path.clone(), id, vec![]).unwrap();
        let initial = sources.begin_read(&path, second).unwrap();
        assert_eq!(old.finish(&mut sources, Some(30.0)), None);
        assert_eq!(initial.finish(&mut sources, Some(10.0)), Some(false));
        let next = sources.begin_read(&path, second).unwrap();
        assert_eq!(next.position, 10.0);
        assert!(sources.begin_read(&path, second).is_none());
        assert_eq!(initial.finish(&mut sources, Some(30.0)), None);
        assert_eq!(next.finish(&mut sources, Some(5.0)), Some(true));
        assert_eq!(sources.source(&path).unwrap().position(), 10.0);
    }

    #[test]
    fn tool_results_are_consumed_only_inside_their_transcript_registration() {
        let path = vec![1];
        let other = vec![2];
        let tool = vec![0xd800];
        let mut sources = SubagentSources::default();
        let first = sources.register(path.clone(), vec![3], vec![4]).unwrap();
        let other_generation = sources.register(other.clone(), vec![3], vec![5]).unwrap();
        sources.record_tool_call(&path, first, tool.clone(), vec![10], 1.0);
        sources.record_tool_call(&other, other_generation, tool.clone(), vec![11], 1.0);
        assert_eq!(
            sources.take_tool_call(&other, other_generation, &tool),
            Some(vec![11])
        );
        assert_eq!(
            sources.take_tool_call(&other, other_generation, &tool),
            None
        );
        sources.remove(&path);
        let next = sources.register(path.clone(), vec![3], vec![4]).unwrap();
        sources.record_tool_call(&path, next, tool.clone(), vec![12], 2.0);
        sources.record_tool_call(&path, first, tool.clone(), vec![13], 2.0);
        sources.clear_tool_calls(&path, first);
        assert_eq!(sources.take_tool_call(&path, first, &tool), None);
        assert_eq!(sources.take_tool_call(&path, next, &tool), Some(vec![12]));
    }

    #[test]
    fn tool_calls_keep_the_existing_fifo_limit_and_strict_expiry_boundary() {
        let path = vec![1];
        let mut sources = SubagentSources::default();
        let generation = sources.register(path.clone(), vec![2], vec![3]).unwrap();
        for id in 0..=u16::try_from(TOOL_CALL_LIMIT).unwrap() {
            sources.record_tool_call(&path, generation, vec![id], vec![id], f64::from(id));
        }
        assert_eq!(sources.pending_tool_calls(), TOOL_CALL_LIMIT);
        assert_eq!(sources.take_tool_call(&path, generation, &[0]), None);
        sources.expire_tool_calls(TOOL_CALL_TTL_MS + 1.0);
        assert_eq!(sources.pending_tool_calls(), TOOL_CALL_LIMIT);
        sources.expire_tool_calls(TOOL_CALL_TTL_MS + 2.0);
        assert_eq!(sources.take_tool_call(&path, generation, &[1]), None);
        assert_eq!(
            sources.take_tool_call(&path, generation, &[2]),
            Some(vec![2])
        );
        sources.clear_tool_calls(&path, generation);
        assert_eq!(sources.pending_tool_calls(), 0);
    }
}
