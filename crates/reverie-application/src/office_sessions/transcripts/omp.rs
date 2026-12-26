//! OMP conversation lookup, claims, and history from the same transcript layout.
mod history;
use super::{
    observations::{jsonl_objects, text},
    response_wire::named,
};
use reverie_contracts::js_json::Object;
use reverie_host::transcript_file::{Identity, TranscriptFile};
use std::{
    cmp::Reverse,
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

pub use history::{History, history};

const HEADER_BYTES: u64 = 8 * 1024;
const SLASH: u16 = b'/' as u16;
static CLAIMS: LazyLock<Mutex<HashSet<Vec<u16>>>> = LazyLock::new(Mutex::default);

/// OMP uses a literal HOME-relative path when it is inside HOME.
pub fn mangle(home: &[u16], directory: &[u16]) -> Vec<u16> {
    let normalized = without_trailing_slash(directory);
    let separator = std::path::MAIN_SEPARATOR as u16;
    let relative = if let Some(suffix) = normalized.strip_prefix(home)
        && (suffix.is_empty() || suffix.first() == Some(&separator))
    {
        suffix
    } else {
        normalized
    };
    relative
        .iter()
        .map(|&unit| if unit == SLASH { b'-' as u16 } else { unit })
        .collect()
}

fn without_trailing_slash(directory: &[u16]) -> &[u16] {
    if directory.len() > 1 {
        directory.strip_suffix(&[SLASH]).unwrap_or(directory)
    } else {
        directory
    }
}

fn root(home: &[u16]) -> PathBuf {
    PathBuf::from(String::from_utf16_lossy(home))
        .join(".omp")
        .join("agent")
        .join("sessions")
}

fn directory(home: &[u16], cwd: &[u16]) -> Option<PathBuf> {
    let mangled = String::from_utf16_lossy(&mangle(home, cwd));
    if mangled.is_empty() {
        return Some(root(home));
    }
    let path = Path::new(&mangled);
    let mut components = path.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Some(root(home).join(path)),
        _ => None,
    }
}

/// Explicit continuation keeps the newest matching filename in the requested directory.
pub fn latest(home: &[u16], cwd: &[u16]) -> Option<String> {
    candidates(home, cwd).into_iter().next().map(|(id, _)| id)
}

/// Check the original header and reserve the conversation in the Office process.
pub fn claim(home: &[u16], cwd: &[u16]) -> Option<Vec<u16>> {
    let candidates = candidates(home, cwd);
    let mut claimed = CLAIMS.lock().ok()?;
    for (_, file) in candidates {
        let Some(bytes) = file.read(HEADER_BYTES) else {
            continue;
        };
        let header = jsonl_objects(&bytes).find_map(|row| Header::read(&row));
        let Some(header) = header.filter(|header| header.cwd == without_trailing_slash(cwd)) else {
            continue;
        };
        if !claimed.contains(&header.id) {
            if !header.id.is_empty() {
                claimed.insert(header.id.clone());
            }
            return Some(header.id);
        }
    }
    None
}

fn candidates(home: &[u16], cwd: &[u16]) -> Vec<(String, SessionFile)> {
    let Some(root) = directory(home, cwd) else {
        return Vec::new();
    };
    let mut candidates: Vec<_> = paths(&root)
        .into_iter()
        .filter_map(|path| {
            let id = filename_id(&path)?.to_owned();
            Some((id, SessionFile::observe(path)?))
        })
        .collect();
    candidates.sort_by_key(|(_, file)| Reverse(file.modified));
    candidates
}

fn filename_id(path: &Path) -> Option<&str> {
    let filename = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let (prefix, id) = filename.rsplit_once('_')?;
    (!prefix.is_empty()
        && !prefix.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        && !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
    .then_some(id)
}

fn paths(root: &Path) -> Vec<PathBuf> {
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

struct SessionFile {
    path: PathBuf,
    identity: Identity,
    length: u64,
    modified: SystemTime,
}

impl SessionFile {
    fn observe(path: PathBuf) -> Option<Self> {
        let metadata = fs::metadata(&path).ok()?;
        metadata.is_file().then_some(Self {
            path,
            identity: Identity::of(&metadata),
            length: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }

    fn read(&self, limit: u64) -> Option<Vec<u8>> {
        let mut file = TranscriptFile::open(&self.path).ok()?;
        if file.identity != self.identity || file.length != self.length {
            return None;
        }
        let expected = limit.min(self.length);
        let bytes = file.read_at(0, expected).ok()?;
        let current = fs::metadata(&self.path).ok()?;
        (bytes.len() as u64 == expected
            && Identity::of(&current) == self.identity
            && current.len() == self.length
            && current.modified().ok()? == self.modified)
            .then_some(bytes)
    }
}

struct Header {
    id: Vec<u16>,
    cwd: Vec<u16>,
}

impl Header {
    fn read(row: &Object) -> Option<Self> {
        if !named(row, "type", "session") {
            return None;
        }
        Some(Self {
            id: text(row.get("id"))?.to_vec(),
            cwd: text(row.get("cwd"))?.to_vec(),
        })
    }
}
