//! Claude transcript history for the session list and project drill-down.
mod preview;
mod project;
mod window;

use super::{
    claude_selection::hex_conversation_name,
    observations::{equals, modified_ms},
};
use reverie_host::transcript_file::{Identity, TranscriptFile};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
use window::Window;

const MIN_BYTES: u64 = 4000;
const SMALL_HEAD: u64 = 16_384;
const LARGE_HEAD: u64 = 131_072;
const TAIL: u64 = 32_768;

pub struct Row {
    pub session_id: String,
    pub working_dir: Vec<u16>,
    pub working_dir_exact: bool,
    pub project_key: String,
    pub size_bytes: u64,
    pub modified_ms: f64,
    pub first_prompt: Option<Vec<u16>>,
    pub last_prompt: Option<Vec<u16>>,
    pub git_branch: Option<Vec<u16>>,
    pub worktree_name: Option<Vec<u16>>,
    pub worktree_repo: Option<Vec<u16>>,
}

pub fn scan(projects: &Path, home: &str, selected: Option<&str>) -> Vec<Row> {
    match selected {
        Some(key)
            if !key.is_empty()
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')) =>
        {
            scan_project(&projects.join(key), key, home)
        }
        Some(_) => Vec::new(),
        None => entries(projects)
            .into_iter()
            .flat_map(|path| {
                let Some(key) = path.file_name().and_then(|name| name.to_str()) else {
                    return Vec::new();
                };
                scan_project(&path, key, home)
            })
            .collect(),
    }
}

fn entries(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort_unstable();
    paths
}

fn scan_project(root: &Path, key: &str, home: &str) -> Vec<Row> {
    let mut decoded = None;
    entries(root)
        .into_iter()
        .filter_map(|path| {
            let id = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
            if !hex_conversation_name(id) || id.bytes().any(|byte| byte.is_ascii_uppercase()) {
                return None;
            }
            let file = Observed::open(&path)?;
            let (head, tail) = file.windows()?;
            if automated(head.entrypoint.as_deref(), tail.entrypoint.as_deref()) || !file.current()
            {
                return None;
            }
            let cwd = head.git.cwd.or(tail.git.cwd);
            let working_dir_exact = cwd.is_some();
            let working_dir = cwd.unwrap_or_else(|| {
                decoded
                    .get_or_insert_with(|| {
                        project::decode(key, home)
                            .encode_utf16()
                            .collect::<Vec<_>>()
                    })
                    .clone()
            });
            Some(Row {
                session_id: id.to_owned(),
                working_dir,
                working_dir_exact,
                project_key: key.to_owned(),
                size_bytes: file.length,
                modified_ms: modified_ms(file.modified),
                first_prompt: head.first_prompt.or(tail.first_prompt),
                last_prompt: tail.last_prompt.or(head.last_prompt),
                git_branch: tail.git.branch.or(head.git.branch),
                worktree_name: head.git.worktree.or(tail.git.worktree),
                worktree_repo: head.git.repository.or(tail.git.repository),
            })
        })
        .collect()
}

fn automated(head: Option<&[u16]>, tail: Option<&[u16]>) -> bool {
    if [head, tail]
        .into_iter()
        .flatten()
        .any(|entry| equals(entry, "cli"))
    {
        return false;
    }
    let Some(entry) = head.or(tail) else {
        return false;
    };
    entry.starts_with(&[115, 100, 107]) && (entry.len() == 3 || entry.get(3) == Some(&45))
}

struct Observed<'a> {
    path: &'a Path,
    identity: Identity,
    length: u64,
    modified: SystemTime,
}

impl<'a> Observed<'a> {
    fn open(path: &'a Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        if !metadata.is_file() || metadata.len() < MIN_BYTES {
            return None;
        }
        Some(Self {
            path,
            identity: Identity::of(&metadata),
            length: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }

    fn current(&self) -> bool {
        fs::metadata(self.path).is_ok_and(|metadata| {
            metadata.is_file()
                && Identity::of(&metadata) == self.identity
                && metadata.len() == self.length
                && metadata.modified().ok() == Some(self.modified)
        })
    }

    fn read(&self, offset: u64, maximum: u64) -> Option<Window> {
        let mut file = TranscriptFile::open(self.path).ok()?;
        if file.identity != self.identity || file.length != self.length {
            return None;
        }
        let wanted = (self.length - offset).min(maximum);
        let bytes = file.read_at(offset, wanted).ok()?;
        if bytes.len() as u64 != wanted {
            return None;
        }
        let chunk = if offset == 0 {
            bytes.as_slice()
        } else {
            let newline = bytes.iter().position(|&byte| byte == b'\n')?;
            &bytes[newline + 1..]
        };
        Some(Window::read(chunk))
    }

    fn windows(&self) -> Option<(Window, Window)> {
        let small = self.read(0, SMALL_HEAD);
        let missing_head = small.is_none();
        let mut head = small.unwrap_or_default();
        if !missing_head
            && self.length > SMALL_HEAD
            && (!head.conversation || head.first_prompt.is_none())
            && let Some(mut wide) = self.read(0, LARGE_HEAD)
        {
            wide.first_prompt = head.first_prompt.or(wide.first_prompt);
            head = wide;
        }
        let needs_tail = self.length > LARGE_HEAD || missing_head;
        let tail = if needs_tail {
            self.read(self.length.saturating_sub(TAIL), TAIL)
                .unwrap_or_default()
        } else {
            Window::default()
        };
        if !head.conversation && !tail.conversation {
            return None;
        }
        Some((head, tail))
    }
}
