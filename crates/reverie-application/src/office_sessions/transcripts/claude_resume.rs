//! Inspect the account copies of an explicitly requested Claude conversation.
mod refresh;
use super::{
    claude_selection::transcript_leaf,
    observations::{equals, modified_ms, text},
};
use reverie_contracts::js_json::{self, Value};
use reverie_host::transcript_file::{Identity, TranscriptFile};
use serde::Serialize;
use sha2::{Digest, Sha256, digest::Output};
use std::{
    collections::HashSet,
    fs,
    io::{self, BufRead, BufReader},
    path::PathBuf,
    sync::RwLock,
    time::{Duration, SystemTime},
};

const AMBIGUOUS: Duration = Duration::from_secs(2);
static RESUME_COPIES: RwLock<()> = RwLock::new(());

pub struct Root {
    pub account: String,
    pub projects: PathBuf,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Copy {
    dir: String,
    path: PathBuf,
    size: u64,
    mtime_ms: f64,
    #[serde(skip)]
    identity: Identity,
    #[serde(skip)]
    modified: SystemTime,
}

impl Copy {
    fn observe(account: &str, path: PathBuf) -> Option<Self> {
        path.to_str()?;
        let metadata = fs::metadata(&path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        let modified = metadata.modified().ok()?;
        Some(Self {
            dir: account.to_owned(),
            path,
            size: metadata.len(),
            mtime_ms: modified_ms(modified),
            identity: Identity::of(&metadata),
            modified,
        })
    }

    fn require_current(&self) -> io::Result<()> {
        let metadata = fs::metadata(&self.path)?;
        if metadata.is_file()
            && Identity::of(&metadata) == self.identity
            && metadata.len() == self.size
            && metadata.modified()? == self.modified
        {
            return Ok(());
        }
        Err(changed_copy())
    }

    fn open(&self) -> io::Result<TranscriptFile> {
        self.require_current()?;
        let file = TranscriptFile::open(&self.path)?;
        if file.identity != self.identity || file.length != self.size {
            return Err(changed_copy());
        }
        Ok(file)
    }

    fn fingerprint(&self) -> io::Result<Output<Sha256>> {
        let mut file = self.open()?;
        let mut hash = Sha256::new();
        let mut reader = BufReader::new(file.snapshot()?);
        let mut read = 0;
        loop {
            let bytes = reader.fill_buf()?;
            if bytes.is_empty() {
                break;
            }
            hash.update(bytes);
            let length = bytes.len();
            read += length as u64;
            reader.consume(length);
        }
        if read != self.size {
            return Err(changed_copy());
        }
        self.require_current()?;
        Ok(hash.finalize())
    }

    fn differs(&self, other: &Self) -> io::Result<bool> {
        Ok(self.size != other.size || self.fingerprint()? != other.fingerprint()?)
    }

    fn has_turn(&self, id: &[u16]) -> io::Result<bool> {
        let mut file = self.open()?;
        let mut reader = BufReader::new(file.snapshot()?);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? != 0 {
            if line
                .split(|&byte| byte == b'\r')
                .any(|row| is_turn(row, id))
            {
                self.require_current()?;
                return Ok(true);
            }
            line.clear();
        }
        self.require_current()?;
        Ok(false)
    }
}

fn changed_copy() -> io::Error {
    io::Error::other("A Claude transcript changed during resume inspection")
}

fn is_turn(row: &[u8], id: &[u16]) -> bool {
    let Ok(Value::Object(entry)) = js_json::parse(&String::from_utf8_lossy(row), 512) else {
        return false;
    };
    text(entry.get("sessionId")) == Some(id)
        && text(entry.get("type"))
            .is_some_and(|kind| equals(kind, "user") || equals(kind, "assistant"))
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum Conflict {
    MissingTarget,
    TargetDiverged,
    Ambiguous,
    NewerElsewhere,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum Decision<'a> {
    Missing,
    Ready {
        older: Vec<&'a Copy>,
    },
    Conflict {
        reason: Conflict,
        newest: &'a Copy,
        copies: &'a [Copy],
        window_seconds: u64,
    },
    RefreshAmbiguous {
        newest: &'a Copy,
        other: &'a Copy,
        window_seconds: u64,
    },
    Unusable {
        copy: &'a Copy,
    },
    #[serde(skip)]
    Refresh {
        newest: &'a Copy,
        target: Vec<&'a Copy>,
    },
    Refreshed {
        refreshed: PathBuf,
        set_aside: Vec<PathBuf>,
    },
}

/// The decision is serialized against this inspection's observed copies.
struct Inspection {
    copies: Vec<Copy>,
}

impl Inspection {
    fn collect(id: &[u16], roots: &[Root]) -> Self {
        let Some(leaf) = transcript_leaf(&String::from_utf16_lossy(id)) else {
            return Self { copies: Vec::new() };
        };
        let mut accounts = HashSet::new();
        let copies = roots
            .iter()
            .filter(|root| accounts.insert(root.account.as_str()))
            .flat_map(|root| account_copies(root, &leaf))
            .collect();
        Self { copies }
    }

    fn decide(&self, id: &[u16], target: &str, refresh: bool) -> io::Result<Decision<'_>> {
        let Some(newest_copy) = newest(self.copies.iter()) else {
            return Ok(Decision::Missing);
        };
        let (local, elsewhere): (Vec<_>, Vec<_>) =
            self.copies.iter().partition(|copy| copy.dir == target);
        let reason = if let Some(current) = newest(local.iter().copied()) {
            match assess(current, &local, &elsewhere)? {
                Assessment::Ready(older) if current.has_turn(id)? => {
                    return Ok(Decision::Ready { older });
                }
                Assessment::Ready(_) => {
                    return Ok(Decision::Unusable { copy: current });
                }
                Assessment::Conflict(reason) => reason,
            }
        } else {
            Conflict::MissingTarget
        };
        if refresh {
            decide_refresh(id, newest_copy, &self.copies, local)
        } else {
            Ok(Decision::Conflict {
                reason,
                newest: newest_copy,
                copies: &self.copies,
                window_seconds: AMBIGUOUS.as_secs(),
            })
        }
    }
}

/// Inspect under the same gate used by explicitly authorized refreshes.
pub fn resume(id: &[u16], target: &str, roots: &[Root], stamp: Option<u64>) -> io::Result<String> {
    let serialize =
        |decision: &Decision<'_>| serde_json::to_string(decision).map_err(io::Error::other);
    match stamp {
        None => {
            let _read = RESUME_COPIES.read().map_err(|_| changed_copy())?;
            serialize(&Inspection::collect(id, roots).decide(id, target, false)?)
        }
        Some(stamp) => {
            let _write = RESUME_COPIES.write().map_err(|_| changed_copy())?;
            let inspection = Inspection::collect(id, roots);
            let decision = inspection.decide(id, target, true)?;
            let decision = if let Decision::Refresh {
                newest,
                target: copies,
            } = decision
            {
                let root = roots
                    .iter()
                    .find(|root| root.account == target)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "Missing target account root")
                    })?;
                refresh::apply(id, root, newest, copies, stamp)?
            } else {
                decision
            };
            serialize(&decision)
        }
    }
}

fn account_copies(root: &Root, leaf: &str) -> Vec<Copy> {
    let Ok(entries) = fs::read_dir(&root.projects) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(leaf))
        .collect();
    paths.sort_unstable();
    paths
        .into_iter()
        .filter_map(|path| Copy::observe(&root.account, path))
        .collect()
}

fn newest<'a>(copies: impl Iterator<Item = &'a Copy>) -> Option<&'a Copy> {
    copies.reduce(|first, next| {
        if next.mtime_ms > first.mtime_ms {
            next
        } else {
            first
        }
    })
}

fn close(a: &Copy, b: &Copy) -> bool {
    (a.mtime_ms - b.mtime_ms).abs() <= AMBIGUOUS.as_secs_f64() * 1_000.0
}

enum Assessment<'a> {
    Ready(Vec<&'a Copy>),
    Conflict(Conflict),
}

fn assess<'a>(
    current: &Copy,
    local: &[&Copy],
    elsewhere: &[&'a Copy],
) -> io::Result<Assessment<'a>> {
    for &other in local {
        if !std::ptr::eq(other, current) && other.differs(current)? {
            return Ok(Assessment::Conflict(Conflict::TargetDiverged));
        }
    }
    let mut older = Vec::new();
    let mut conflict = None;
    for &other in elsewhere {
        if !other.differs(current)? {
            continue;
        }
        if close(other, current) {
            conflict = Some(Conflict::Ambiguous);
        } else if other.mtime_ms > current.mtime_ms {
            conflict = Some(Conflict::NewerElsewhere);
        } else {
            older.push(other);
        }
    }
    Ok(conflict.map_or(Assessment::Ready(older), Assessment::Conflict))
}

fn decide_refresh<'a>(
    id: &[u16],
    newest: &'a Copy,
    copies: &'a [Copy],
    target: Vec<&'a Copy>,
) -> io::Result<Decision<'a>> {
    for other in copies {
        if !std::ptr::eq(other, newest) && close(other, newest) && other.differs(newest)? {
            return Ok(Decision::RefreshAmbiguous {
                newest,
                other,
                window_seconds: AMBIGUOUS.as_secs(),
            });
        }
    }
    if newest.has_turn(id)? {
        Ok(Decision::Refresh { newest, target })
    } else {
        Ok(Decision::Unusable { copy: newest })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_transcript_replaced_after_observation() {
        let suffix = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let projects =
            std::env::temp_dir().join(format!("reverie-resume-{}-{suffix}", std::process::id()));
        fs::create_dir(&projects).unwrap();
        let project = projects.join("case");
        fs::create_dir(&project).unwrap();
        let id = "00000009-000b-4000-8000-00000000000e";
        let path = project.join(format!("{id}.jsonl"));
        let row = format!(r#"{{"sessionId":"{id}","type":"user"}}"#);
        fs::write(&path, &row).unwrap();
        let id: Vec<_> = id.encode_utf16().collect();
        let inspection = Inspection::collect(
            &id,
            &[Root {
                account: "own".to_owned(),
                projects: projects.clone(),
            }],
        );
        fs::rename(&path, project.join("prior.jsonl")).unwrap();
        fs::write(&path, &row).unwrap();
        let decision = inspection.decide(&id, "own", false);
        fs::remove_dir_all(projects).unwrap();
        assert!(decision.is_err());
    }
}
