use super::decimal;
use serde::{Deserialize, Serialize};

const DIRECTORY: u32 = 0o040000;
const FILE: u32 = 0o100000;
const SOCKET: u32 = 0o140000;
const FILE_TYPE: u32 = 0o170000;
const EXECUTE: u32 = 0o111;
const MAX_WIRE: usize = 512 * 1024;

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(super) struct FileStat {
    dev: String,
    ino: String,
    rdev: String,
    uid: u32,
    gid: u32,
    mode: u32,
    size: String,
    changed: String,
    modified: String,
}

impl FileStat {
    fn immutable(&self, execute: bool) -> bool {
        self.uid == 0
            && self.mode & FILE_TYPE == FILE
            && self.mode & 0o7222 == 0
            && (!execute || self.mode & EXECUTE != 0)
            && self.identity()
            && decimal(&self.size).is_some_and(|size| size > 0)
            && decimal(&self.changed).is_some()
            && decimal(&self.modified).is_some()
    }

    fn identity(&self) -> bool {
        decimal(&self.dev).is_some()
            && decimal(&self.ino).is_some_and(|inode| inode > 0)
            && decimal(&self.rdev).is_some()
    }

    fn socket(&self, uid: u32) -> Option<String> {
        let execute = self.mode & EXECUTE;
        let attached = (self.mode & 0o444) >> 2;
        (self.mode & FILE_TYPE == SOCKET
            && self.uid == uid
            && (execute == 0 || execute == attached)
            && self.identity())
        .then(|| {
            format!(
                "{}:{}:{}:{}:{}:{}",
                self.dev,
                self.ino,
                self.rdev,
                self.uid,
                self.gid,
                self.mode & !EXECUTE
            )
        })
    }
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
struct Parent {
    path: String,
    uid: u32,
    mode: u32,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(super) struct FileObservation {
    path: String,
    stat: FileStat,
    parents: Vec<Parent>,
}

impl FileObservation {
    pub(super) fn matches(&self, path: &str, stat: &FileStat) -> bool {
        self.path == path && self.stat == *stat
    }

    fn immutable(&self, execute: bool) -> bool {
        canonical(&self.path) && self.stat.immutable(execute) && self.ancestry(0)
    }

    fn ancestry(&self, uid: u32) -> bool {
        if !(1..=128).contains(&self.parents.len()) {
            return false;
        }
        let mut parent = dirname(&self.path);
        for evidence in &self.parents {
            if parent != Some(evidence.path.as_str())
                || (evidence.uid != 0 && evidence.uid != uid)
                || evidence.mode & FILE_TYPE != DIRECTORY
                || (evidence.mode & 0o022 != 0 && evidence.mode & 0o1000 == 0)
            {
                return false;
            }
            parent = dirname(&evidence.path);
        }
        parent.is_none()
    }
}

pub fn socket_stamp(wire: &str, path: &str, name: &str, uid: u32) -> Option<String> {
    if wire.len() > MAX_WIRE || !canonical(path) || path.rsplit('/').next()? != name {
        return None;
    }
    let evidence: FileObservation = serde_json::from_str(wire).ok()?;
    let parent = evidence.parents.first()?;
    if evidence.path != path
        || parent.uid != uid
        || parent.mode & 0o077 != 0
        || !evidence.ancestry(uid)
    {
        return None;
    }
    evidence.stat.socket(uid)
}

fn dirname(path: &str) -> Option<&str> {
    if path == "/" {
        return None;
    }
    let (parent, _) = path.rsplit_once('/')?;
    Some(if parent.is_empty() { "/" } else { parent })
}

fn canonical(path: &str) -> bool {
    let Some(tail) = path.strip_prefix('/') else {
        return false;
    };
    path.encode_utf16().count() <= 4096
        && !path.contains(['\0', '\r', '\n'])
        && (tail.is_empty() || tail.split('/').all(|part| !matches!(part, "" | "." | "..")))
}

fn immutable_store_path(path: &str) -> bool {
    let Some((prefix, _)) = path
        .strip_prefix("/nix/store/")
        .and_then(|tail| tail.split_once('/'))
    else {
        return false;
    };
    let Some((hash, name)) = prefix.split_once('-') else {
        return false;
    };
    hash.len() == 32
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+._?=-".contains(&byte))
        && canonical(path)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    version: u8,
    purpose: String,
    executables: Executables<Pin>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Executables<T> {
    #[serde(rename = "/bin/docker")]
    pub(super) docker: T,
    #[serde(rename = "/bin/bash")]
    pub(super) bash: T,
    #[serde(rename = "/bin/tmux")]
    pub(super) tmux: T,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    entry: String,
    executable: String,
    argv0: String,
}

impl Manifest {
    pub fn read(wire: &str) -> Option<Self> {
        if wire.len() > 16_384 {
            return None;
        }
        let value: Self = serde_json::from_str(wire).ok()?;
        let pins = &value.executables;
        (value.version == 1
            && value.purpose == "reverie-docker-viewer-executables-v1"
            && pins.docker.valid(None)
            && pins.bash.valid(Some("/bin/bash"))
            && pins.tmux.valid(Some("/bin/tmux")))
        .then_some(value)
    }

    pub(super) fn confirms(&self, files: &Executables<PinObservation>) -> bool {
        files.docker.confirms(&self.executables.docker)
            && files.bash.confirms(&self.executables.bash)
            && files.tmux.confirms(&self.executables.tmux)
    }
}

impl Pin {
    fn valid(&self, fixed: Option<&str>) -> bool {
        immutable_store_path(&self.entry)
            && immutable_store_path(&self.executable)
            && self.argv0 == fixed.unwrap_or(&self.executable)
            && (fixed.is_none() || self.entry == self.executable)
    }
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(super) struct ManifestObservation {
    #[serde(flatten)]
    file: FileObservation,
    text: String,
}

impl ManifestObservation {
    pub(super) fn confirm(&self, files: &Executables<PinObservation>) -> bool {
        immutable_store_path(&self.file.path)
            && self.file.immutable(false)
            && Manifest::read(&self.text).is_some_and(|manifest| manifest.confirms(files))
    }
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(super) struct PinObservation {
    #[serde(flatten)]
    pub(super) leaf: FileObservation,
    pub(super) entry: FileObservation,
    pub(super) argv0: String,
}

impl PinObservation {
    fn confirms(&self, expected: &Pin) -> bool {
        self.leaf.path == expected.executable
            && self.entry.path == expected.entry
            && self.argv0 == expected.argv0
            && self.leaf.immutable(true)
            && self.entry.immutable(true)
    }

    pub(super) fn wrapped(&self) -> bool {
        self.entry.path != self.leaf.path
    }
}
