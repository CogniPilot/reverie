//! Codex rollout rows and session aliases shared by history and reboot restore.
mod prompts;

use super::{METADATA_HEAD_BYTES, ORIGINATOR_PREFIX, Rollout, Stamp, cache::Recent, rollouts};
use crate::office_sessions::transcripts::{
    observations::{equals, jsonl_objects, modified_ms, object, text},
    response_wire::named,
};
use prompts::Previews;
use reverie_host::transcript_file::{Identity, TranscriptFile};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

const MAX_DEPTH: usize = 5;
const MAX_ROWS: usize = 400;
const MAX_TAIL_READS: usize = 100;
const TAIL_BYTES: u64 = 65_536;

#[derive(Default)]
pub struct CodexHistory {
    cache: Recent<PathBuf, Cached, 4096>,
}

pub struct Row {
    pub thread: Vec<u16>,
    pub cwd: Vec<u16>,
    pub originator: Option<Vec<u16>>,
    pub size: u64,
    pub modified_ms: f64,
    pub first_prompt: Option<Vec<u16>>,
    pub last_prompt: Option<Vec<u16>>,
}

#[derive(Clone)]
struct Cached {
    stamp: Stamp,
    metadata: Metadata,
}

#[derive(Clone, Default)]
struct Metadata {
    thread: Option<Vec<u16>>,
    cwd: Option<Vec<u16>>,
    originator: Option<Vec<u16>>,
    source: Option<Vec<u16>>,
    first_prompt: Option<Vec<u16>>,
}

impl CodexHistory {
    pub fn scan(&self, root: &Path, previews: bool) -> Vec<Row> {
        let mut files = rollouts(root, Some(MAX_DEPTH));
        files.sort_by(|a, b| {
            b.stamp
                .modified
                .cmp(&a.stamp.modified)
                .then_with(|| a.path.cmp(&b.path))
        });
        let mut rows = Vec::new();
        for file in files {
            let Some(row) = self.row(&file, previews, rows.len() < MAX_TAIL_READS) else {
                continue;
            };
            rows.push(row);
            if rows.len() == MAX_ROWS {
                break;
            }
        }
        rows
    }

    fn row(&self, file: &Rollout, previews: bool, tail_allowed: bool) -> Option<Row> {
        let meta = self.metadata(file)?;
        let thread = meta.thread.filter(|id| !id.is_empty())?;
        let cwd = meta.cwd.filter(|cwd| !cwd.is_empty())?;
        if meta
            .source
            .as_deref()
            .is_some_and(|source| equals(source, "subagent"))
        {
            return None;
        }
        let first_prompt = if previews { meta.first_prompt } else { None };
        let last_prompt = if previews && tail_allowed {
            tail_prompt(file, file.open()?).or_else(|| first_prompt.clone())
        } else {
            first_prompt.clone()
        };
        if !current_rollout(file) {
            return None;
        }
        Some(Row {
            thread,
            cwd,
            originator: meta.originator,
            size: file.stamp.length,
            modified_ms: modified_ms(file.stamp.modified),
            first_prompt,
            last_prompt,
        })
    }

    fn metadata(&self, file: &Rollout) -> Option<Metadata> {
        if let Some(cached) = self
            .cache
            .get(&file.path)
            .filter(|cached| cached.stamp == file.stamp)
        {
            return Some(cached.metadata);
        }
        let mut input = file.open()?;
        let expected = file.stamp.length.min(METADATA_HEAD_BYTES);
        let head = input.read_at(0, expected).ok()?;
        if head.len() as u64 != expected || !current_rollout(file) {
            return None;
        }
        let metadata = parse_head(&head);
        if metadata
            .thread
            .as_ref()
            .is_some_and(|thread| !thread.is_empty())
            && (metadata.first_prompt.is_some() || expected == METADATA_HEAD_BYTES)
        {
            self.cache.put(
                file.path.clone(),
                Cached {
                    stamp: file.stamp.clone(),
                    metadata: metadata.clone(),
                },
            );
        }
        Some(metadata)
    }
}

fn current_rollout(file: &Rollout) -> bool {
    fs::symlink_metadata(&file.path).is_ok_and(|meta| {
        meta.is_file()
            && Identity::of(&meta) == file.stamp.identity
            && (meta.len() > file.stamp.length
                || (meta.len() == file.stamp.length
                    && meta.modified().ok() == Some(file.stamp.modified)))
    })
}

fn parse_head(bytes: &[u8]) -> Metadata {
    let mut metadata = Metadata::default();
    let mut first = Previews::default();
    for row in jsonl_objects(bytes) {
        let Some(payload) = object(row.get("payload")) else {
            continue;
        };
        let session = named(&row, "type", "session_meta");
        if session || named(&row, "type", "turn_context") {
            metadata.cwd = metadata
                .cwd
                .or_else(|| text(payload.get("cwd")).map(<[u16]>::to_vec));
        }
        if session {
            metadata.thread = metadata.thread.or_else(|| {
                text(payload.get("id"))
                    .filter(|id| !id.is_empty())
                    .or_else(|| text(payload.get("session_id")))
                    .map(<[u16]>::to_vec)
            });
            metadata.originator = metadata
                .originator
                .or_else(|| text(payload.get("originator")).map(<[u16]>::to_vec));
            metadata.source = metadata
                .source
                .or_else(|| text(payload.get("thread_source")).map(<[u16]>::to_vec));
        }
        first.observe(&row, payload, true);
    }
    metadata.first_prompt = first.finish();
    metadata
}

fn tail_prompt(file: &Rollout, mut input: TranscriptFile) -> Option<Vec<u16>> {
    let offset = file.stamp.length.saturating_sub(TAIL_BYTES);
    let limit = file.stamp.length - offset;
    let bytes = input.read_at(offset, limit).ok()?;
    if bytes.len() as u64 != limit {
        return None;
    }
    let complete = if offset == 0 {
        bytes.as_slice()
    } else {
        let newline = bytes.iter().position(|byte| *byte == b'\n')?;
        &bytes[newline + 1..]
    };
    let mut last = Previews::default();
    for row in jsonl_objects(complete) {
        if let Some(payload) = object(row.get("payload")) {
            last.observe(&row, payload, false);
        }
    }
    last.finish()
}

pub struct ThreadInput {
    pub thread: Vec<u16>,
    pub originator: Option<Vec<u16>>,
}

pub struct ThreadAlias {
    pub session: Vec<u16>,
    pub thread: Vec<u16>,
}

/// Rows arrive newest first. A pane's own originator selects its first row.
pub fn aliases(rows: Vec<ThreadInput>) -> Vec<ThreadAlias> {
    let prefix: Vec<_> = ORIGINATOR_PREFIX.encode_utf16().collect();
    let mut seen = HashSet::new();
    rows.into_iter()
        .filter_map(|row| {
            let owner = row.originator.as_deref()?.strip_prefix(prefix.as_slice())?;
            if owner.is_empty()
                || owner
                    .iter()
                    .any(|unit| matches!(unit, 10 | 13 | 0x2028 | 0x2029))
            {
                return None;
            }
            seen.insert(owner.to_vec()).then(|| ThreadAlias {
                session: owner.to_vec(),
                thread: row.thread,
            })
        })
        .collect()
}
