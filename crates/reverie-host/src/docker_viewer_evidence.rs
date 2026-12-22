//! Bounded read-only Linux evidence for the Docker viewer proof. It runs no
//! program and sends no signal. What it returns is data, never authority.
use nix::sys::statfs::statfs;
use reverie_contracts::docker_viewer::{Manifest, Observation, socket_stamp};
use serde_json::{Map, Value, json};
use std::{
    fs::{self, Metadata, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const EXECUTABLES: [&str; 3] = ["/bin/docker", "/bin/bash", "/bin/tmux"];
const MAX_PATH: usize = 4096;
const MAX_PARENTS: usize = 128;
const MAX_PID: u32 = i32::MAX as u32;
/// Packaging alone selects the manifest. No request, environment or instance
/// configuration can redirect it. A build without one reads no process.
const PACKAGED_MANIFEST: Option<&str> = option_env!("REVERIE_FIXED_DOCKER_VIEWER_MANIFEST");

pub struct ViewerEvidence {
    manifest: PathBuf,
    uid: u32,
}

impl ViewerEvidence {
    pub fn packaged() -> Option<Self> {
        let manifest = PathBuf::from(PACKAGED_MANIFEST?);
        manifest.is_absolute().then(|| Self {
            manifest,
            uid: crate::native::uid(),
        })
    }

    pub fn uid(&self) -> u32 {
        self.uid
    }

    /// One process of this account, read between two reads of its own stat.
    pub fn process(&self, pid: u32) -> Option<Observation> {
        let before = Process::open(pid, self.uid)?;
        let text = lossy(read(&self.manifest, 16_384, 0)?);
        before.observe(pins(&self.manifest, text, |name| PathBuf::from(name))?)
    }

    /// The stamp of this account's private tmux socket at exactly `path`, with the process
    /// that answers on it now: the file's identity, then the peer's process id and birth. A
    /// listener that took the path's place, also on a reused inode number, has another peer.
    pub fn socket(&self, path: &str, name: &str) -> Option<ServerSocket> {
        let stamp = socket_stamp(&socket_facts(path)?.to_string(), path, name, self.uid)?;
        let (peer, birth) = peer(path, self.uid)?;
        Some(ServerSocket {
            stamp: format!("{stamp}:{peer}:{birth}"),
            peer,
        })
    }
}

/// The physical stamp of the Office socket and the process that answered on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerSocket {
    pub stamp: String,
    pub peer: u32,
}

/// The process of this account that accepts on the socket at `path`, and its birth. The
/// connection is made without waiting and closed at once, without a word: tmux drops a client
/// that never identifies itself.
fn peer(path: &str, uid: u32) -> Option<(u32, String)> {
    use nix::sys::socket::{
        AddressFamily, SockFlag, SockType, UnixAddr, connect, getsockopt, socket,
        sockopt::PeerCredentials,
    };
    let stream = socket(
        AddressFamily::Unix,
        SockType::Stream,
        SockFlag::SOCK_NONBLOCK | SockFlag::SOCK_CLOEXEC,
        None,
    )
    .ok()?;
    connect(
        std::os::fd::AsRawFd::as_raw_fd(&stream),
        &UnixAddr::new(path).ok()?,
    )
    .ok()?;
    let credentials = getsockopt(&stream, PeerCredentials).ok()?;
    let pid = u32::try_from(credentials.pid()).ok()?;
    if credentials.uid() != uid || !(2..=MAX_PID).contains(&pid) {
        return None;
    }
    Some((pid, birth(pid, uid)?))
}

/// A process's start time from its `stat`, the field after the 21 that follow its name.
fn birth(pid: u32, uid: u32) -> Option<String> {
    let stat = lossy(read(Path::new(&format!("/proc/{pid}/stat")), 8192, uid)?);
    let (head, tail) = stat.rsplit_once(") ")?;
    if head.split_once(" (")?.0 != pid.to_string() {
        return None;
    }
    let birth = tail.split_ascii_whitespace().nth(19)?;
    (!birth.is_empty() && birth.bytes().all(|byte| byte.is_ascii_digit())).then(|| birth.into())
}

/// The manifest file with its text, and each pinned executable found from
/// its fixed entry name.
fn pins(manifest: &Path, text: String, entry: impl Fn(&str) -> PathBuf) -> Option<(Value, Value)> {
    let mut manifest = file(manifest)?;
    let pinned = serde_json::to_value(Manifest::read(&text)?).ok()?;
    manifest["text"] = Value::String(text);
    let mut executables = Map::new();
    for name in EXECUTABLES {
        let pin = &pinned["executables"][name];
        let entry = file(&entry(name))?;
        let mut leaf = file(Path::new(pin["executable"].as_str()?))?;
        if entry["path"] != pin["entry"] || leaf["path"] != pin["executable"] {
            return None;
        }
        leaf["entry"] = entry;
        leaf["argv0"] = pin["argv0"].clone();
        executables.insert(name.to_owned(), leaf);
    }
    Some((manifest, Value::Object(executables)))
}

/// The first reads of one process. `finish` repeats the ones that can move.
struct Process {
    pid: u32,
    root: PathBuf,
    uid: u32,
    self_stat: String,
    stat: String,
}

impl Process {
    fn open(pid: u32, uid: u32) -> Option<Self> {
        if !(2..=MAX_PID).contains(&pid) {
            return None;
        }
        let root = PathBuf::from(format!("/proc/{pid}"));
        let directory = fs::symlink_metadata(&root).ok()?;
        if !directory.is_dir() || directory.uid() != uid {
            return None;
        }
        Some(Self {
            self_stat: lossy(read(Path::new("/proc/self/stat"), 8192, uid)?),
            stat: lossy(read(&root.join("stat"), 8192, uid)?),
            pid,
            root,
            uid,
        })
    }

    fn observe(self, (manifest, executables): (Value, Value)) -> Option<Observation> {
        let (pid, uid) = (self.pid, self.uid);
        let (mut facts, cmdline) = self.finish()?;
        facts.insert("manifest".to_owned(), manifest);
        facts.insert("executables".to_owned(), executables);
        let wire = Value::Object(facts).to_string();
        Observation::read(&wire, &cmdline, pid, std::process::id(), uid)
    }

    fn finish(self) -> Option<(Map<String, Value>, Vec<u8>)> {
        let text = |name: &str, maximum| read(&self.root.join(name), maximum, self.uid).map(lossy);
        let namespace = || link(&self.root.join("ns/pid"));
        let procfs = u32::try_from(statfs("/proc").ok()?.filesystem_type().0).ok()?;
        let mut facts = Map::new();
        let mut set = |key: &str, value: Value| facts.insert(key.to_owned(), value);
        set("procfs", json!(procfs));
        set("selfStat", json!(self.self_stat));
        set(
            "selfNamespace",
            json!(link(Path::new("/proc/self/ns/pid"))?),
        );
        set("namespace", json!(namespace()?));
        set("directoryUid", json!(self.uid));
        set("stat", json!(self.stat));
        set("status", json!(text("status", 65_536)?));
        let cmdline = read(&self.root.join("cmdline"), 262_144, self.uid)?;
        let exe = self.root.join("exe");
        set("exe", json!(link(&exe)?));
        set("exeStat", stat_of(&fs::metadata(&exe).ok()?));
        set("statusAfter", json!(text("status", 65_536)?));
        set("namespaceAfter", json!(namespace()?));
        set("statAfter", json!(text("stat", 8192)?));
        Some((facts, cmdline))
    }
}

fn socket_facts(path: &str) -> Option<Value> {
    if !normal(path) {
        return None;
    }
    let named = Path::new(path);
    let real = fs::canonicalize(named).ok()?;
    Some(json!({
        "path": real.to_str()?,
        "stat": stat_of(&fs::symlink_metadata(named).ok()?),
        "parents": parents(named)?,
    }))
}

/// A file at its canonical path with every directory above it.
fn file(path: &Path) -> Option<Value> {
    let canonical = fs::canonicalize(path).ok()?;
    let text = canonical.to_str()?;
    if !normal(text) {
        return None;
    }
    Some(json!({
        "path": text,
        "stat": stat_of(&fs::metadata(&canonical).ok()?),
        "parents": parents(&canonical)?,
    }))
}

fn parents(path: &Path) -> Option<Vec<Value>> {
    let mut found = Vec::new();
    let mut parent = path.parent()?;
    loop {
        if found.len() >= MAX_PARENTS {
            return None;
        }
        let stat = fs::symlink_metadata(parent).ok()?;
        found.push(json!({"path": parent.to_str()?, "uid": stat.uid(), "mode": stat.mode()}));
        match parent.parent() {
            Some(next) => parent = next,
            None => return Some(found),
        }
    }
}

fn stat_of(stat: &Metadata) -> Value {
    let nanoseconds = |seconds: i64, fraction: i64| {
        (i128::from(seconds) * 1_000_000_000 + i128::from(fraction)).to_string()
    };
    json!({
        "dev": stat.dev().to_string(),
        "ino": stat.ino().to_string(),
        "rdev": stat.rdev().to_string(),
        "uid": stat.uid(),
        "gid": stat.gid(),
        "mode": stat.mode(),
        "size": stat.size().to_string(),
        "changed": nanoseconds(stat.ctime(), stat.ctime_nsec()),
        "modified": nanoseconds(stat.mtime(), stat.mtime_nsec()),
    })
}

/// A bounded regular file of `owner`, never through a final symlink.
fn read(path: &Path, maximum: usize, owner: u32) -> Option<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let stat = file.metadata().ok()?;
    if !stat.is_file() || stat.uid() != owner {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(maximum as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= maximum).then_some(bytes)
}

fn link(path: &Path) -> Option<String> {
    fs::read_link(path)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}

fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

fn normal(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|tail| {
        path.encode_utf16().count() <= MAX_PATH
            && !path.contains(['\0', '\r', '\n'])
            && (tail.is_empty() || tail.split('/').all(|part| !matches!(part, "" | "." | "..")))
    })
}

#[cfg(test)]
mod tests;
