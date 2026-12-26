//! Select the Codex rollout belonging to an admitted pane.
mod cache;
pub mod history;

use super::{
    codex_response,
    observations::{object, text},
    response_wire::named,
};
use cache::Recent;
use reverie_contracts::js_json::{self, Value};
use reverie_host::transcript_file::{Identity, TranscriptFile};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

const HISTORY_WINDOW_MS: f64 = 15_000.0;
const HISTORY_TAIL_BYTES: u64 = 65_536;
const METADATA_HEAD_BYTES: u64 = 131_072;
const ORIGINATOR_PREFIX: &str = "reverie_";

#[derive(Default)]
pub struct CodexRollouts {
    pins: Recent<(PathBuf, String), Pin, 1024>,
    headers: Recent<PathBuf, CachedHeader, 4096>,
}

pub struct PaneObservation {
    pub session: String,
    pub working_dir: String,
    pub last_submit_at: f64,
    pub resume_id: Option<String>,
    pub sibling_submits: Vec<f64>,
}

#[derive(Clone)]
struct Pin {
    submitted: f64,
    thread: String,
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    identity: Identity,
    length: u64,
    modified: SystemTime,
}

struct Rollout {
    path: PathBuf,
    stamp: Stamp,
}

impl Rollout {
    fn open(&self) -> Option<TranscriptFile> {
        let file = TranscriptFile::open(&self.path).ok()?;
        (file.identity == self.stamp.identity && file.length >= self.stamp.length).then_some(file)
    }
}

#[derive(Clone, Default)]
struct Header {
    originator: Option<String>,
    cwd: Option<String>,
}

#[derive(Clone)]
struct CachedHeader {
    stamp: Stamp,
    header: Header,
}

impl CodexRollouts {
    pub fn response(&self, home: &Path, pane: &PaneObservation, full: bool) -> Option<Value> {
        let rollout = self.select(home, pane)?;
        codex_response::read(rollout.open()?, full).ok()
    }

    fn select(&self, home: &Path, pane: &PaneObservation) -> Option<Rollout> {
        let mut files = rollouts(&home.join("sessions"), None);
        files.sort_by_key(|file| std::cmp::Reverse(file.stamp.modified));
        if let Some(thread) = self.history_thread(home, pane)
            && let Some(index) = thread_index(&files, &thread)
        {
            return Some(files.swap_remove(index));
        }
        let index = self.preferred_index(&files, pane)?;
        Some(files.swap_remove(index))
    }

    fn preferred_index(&self, files: &[Rollout], pane: &PaneObservation) -> Option<usize> {
        let resume = pane
            .resume_id
            .as_deref()
            .filter(|id| resume_uuid(id))
            .and_then(|id| thread_index(files, id));
        let expected = format!("{ORIGINATOR_PREFIX}{}", pane.session);
        let directory = pane.working_dir.to_lowercase();
        let mut fallback = None;
        for (index, file) in files.iter().enumerate() {
            if resume
                .is_some_and(|match_index| file.stamp.modified < files[match_index].stamp.modified)
            {
                break;
            }
            let Some(meta) = self.header(file) else {
                continue;
            };
            if meta.originator.as_deref() == Some(expected.as_str()) {
                return Some(index);
            }
            if resume.is_none() && fallback.is_none() && meta.matches_unclaimed(&directory) {
                fallback = Some(index);
            }
        }
        resume.or(fallback)
    }

    fn history_thread(&self, home: &Path, pane: &PaneObservation) -> Option<String> {
        if pane.last_submit_at == 0.0 || !pane.last_submit_at.is_finite() {
            return None;
        }
        let key = (home.to_path_buf(), pane.session.clone());
        if let Some(pin) = self
            .pins
            .get(&key)
            .filter(|pin| pin.submitted == pane.last_submit_at)
        {
            return Some(pin.thread);
        }
        let mut history = TranscriptFile::open(&home.join("history.jsonl")).ok()?;
        let tail = history
            .read_at(
                history.length.saturating_sub(HISTORY_TAIL_BYTES),
                HISTORY_TAIL_BYTES,
            )
            .ok()?;
        let thread = closest(&String::from_utf8_lossy(&tail), pane)?;
        self.pins.put(
            key,
            Pin {
                submitted: pane.last_submit_at,
                thread: thread.clone(),
            },
        );
        Some(thread)
    }

    fn header(&self, file: &Rollout) -> Option<Header> {
        if let Some(cached) = self
            .headers
            .get(&file.path)
            .filter(|cached| cached.stamp == file.stamp)
        {
            return Some(cached.header);
        }
        let mut opened = file.open()?;
        let head = opened
            .read_at(0, opened.length.min(METADATA_HEAD_BYTES))
            .ok()?;
        let header = read_header(&String::from_utf8_lossy(&head));
        if header.has_identity() {
            self.headers.put(
                file.path.clone(),
                CachedHeader {
                    stamp: file.stamp.clone(),
                    header: header.clone(),
                },
            );
        }
        Some(header)
    }
}

impl Header {
    fn has_identity(&self) -> bool {
        nonempty(self.cwd.as_deref()) || nonempty(self.originator.as_deref())
    }

    fn matches_unclaimed(&self, directory: &str) -> bool {
        !self
            .originator
            .as_deref()
            .is_some_and(|owner| owner.starts_with(ORIGINATOR_PREFIX))
            && self
                .cwd
                .as_deref()
                .is_some_and(|cwd| cwd.to_lowercase() == directory)
    }
}

fn rollouts(root: &Path, max_depth: Option<usize>) -> Vec<Rollout> {
    let mut files = Vec::new();
    let mut directories: Vec<_> = fs::read_dir(root).into_iter().collect();
    while let Some(directory) = directories.last_mut() {
        let Some(entry) = directory.next() else {
            directories.pop();
            continue;
        };
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            if max_depth.is_none_or(|limit| directories.len() <= limit) {
                directories.extend(fs::read_dir(path));
            }
        } else if kind.is_file()
            && path.extension() == Some(OsStr::new("jsonl"))
            && let Some(stamp) = stamp(&entry)
        {
            files.push(Rollout { path, stamp });
        }
    }
    files
}

fn stamp(entry: &fs::DirEntry) -> Option<Stamp> {
    let metadata = entry.metadata().ok()?;
    if !metadata.is_file() || metadata.len() < 100 {
        return None;
    }
    Some(Stamp {
        identity: Identity::of(&metadata),
        length: metadata.len(),
        modified: metadata.modified().ok()?,
    })
}

fn closest(tail: &str, pane: &PaneObservation) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    for (thread, submitted) in tail.lines().filter_map(history_entry) {
        let distance = (submitted - pane.last_submit_at).abs();
        if distance > HISTORY_WINDOW_MS
            || pane
                .sibling_submits
                .iter()
                .any(|other| (submitted - other).abs() < distance)
        {
            continue;
        }
        // Codex credits the first history row at equal distance.
        if best
            .as_ref()
            .is_none_or(|(previous, _)| distance < *previous)
        {
            best = Some((distance, thread));
        }
    }
    best.map(|(_, thread)| thread)
}

fn history_entry(line: &str) -> Option<(String, f64)> {
    let Value::Object(row) = js_json::parse(line, 128).ok()? else {
        return None;
    };
    let Value::Number(seconds) = row.get("ts")? else {
        return None;
    };
    let thread = String::from_utf16(text(row.get("session_id"))?).ok()?;
    let submitted = seconds * 1000.0;
    (!thread.is_empty() && submitted.is_finite()).then_some((thread, submitted))
}

fn read_header(head: &str) -> Header {
    let mut header = Header::default();
    for line in head.lines() {
        let Ok(Value::Object(row)) = js_json::parse(line, 512) else {
            continue;
        };
        let Some(payload) = object(row.get("payload")) else {
            continue;
        };
        let session = named(&row, "type", "session_meta");
        if session || named(&row, "type", "turn_context") {
            header.cwd = header
                .cwd
                .or_else(|| text(payload.get("cwd")).map(String::from_utf16_lossy));
        }
        if session {
            header.originator = header
                .originator
                .or_else(|| text(payload.get("originator")).map(String::from_utf16_lossy));
        }
        if nonempty(header.cwd.as_deref()) && nonempty(header.originator.as_deref()) {
            break;
        }
    }
    header
}

fn nonempty(value: Option<&str>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

fn thread_index(files: &[Rollout], id: &str) -> Option<usize> {
    let suffix = format!("-{id}.jsonl");
    files.iter().position(|file| {
        file.path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.ends_with(&suffix))
    })
}

fn resume_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'),
        })
}

#[cfg(test)]
mod tests;
