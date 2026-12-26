//! Transcript discovery and submit-time correlation for an admitted Claude pane.
use super::observations::text;
use reverie_contracts::{
    cli_launch::token_matches,
    js_json::{self, Value},
};
use reverie_host::transcript_file::TranscriptFile;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const HISTORY_MATCH_MS: f64 = 10_000.0;
const HISTORY_TAIL_BYTES: u64 = 256 * 1024;

pub struct Selection {
    pub session_id: String,
    pub path: PathBuf,
}

/// Prefer the recorded conversation, then the Reverie session id, then an
/// unambiguous UUID prefix from an older restored tmux name.
pub fn find(root: &Path, conversation: &str, session: &str) -> Option<Selection> {
    let projects = projects(root)?;
    for id in [conversation, session]
        .into_iter()
        .filter(|id| valid_name(id))
    {
        if let Some(path) = projects
            .iter()
            .map(|project| transcript_path(project, id))
            .find(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_file()))
        {
            return Some(Selection {
                session_id: id.to_owned(),
                path,
            });
        }
    }
    recovered(&projects, restored_prefix(session)?)
}

fn projects(root: &Path) -> Option<Vec<PathBuf>> {
    Some(
        fs::read_dir(root)
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect(),
    )
}

fn transcript_path(project: &Path, id: &str) -> PathBuf {
    project.join(format!("{id}.jsonl"))
}

#[derive(Default)]
pub struct LegacyRelaunch {
    pub pinned: Option<Vec<u16>>,
    pub rejected: Vec<Vec<u16>>,
}

/// Legacy local profiles pin an exact name that would collide with a fresh launch.
/// The caller supplies the native conversation's ordered candidates.
pub fn legacy_relaunch(
    root: &Path,
    candidates: Vec<Vec<u16>>,
    token_pattern: Option<&str>,
) -> LegacyRelaunch {
    let mut result = LegacyRelaunch::default();
    for candidate in candidates
        .into_iter()
        .filter(|candidate| !candidate.is_empty())
    {
        if token_pattern.is_some_and(|pattern| !token_matches(pattern, &candidate)) {
            result.rejected.push(candidate);
        } else if legacy_name_exists(root, &String::from_utf16_lossy(&candidate)) {
            result.pinned = Some(candidate);
            break;
        }
    }
    result
}

fn legacy_name_exists(root: &Path, id: &str) -> bool {
    let Some(name) = transcript_leaf(id) else {
        return false;
    };
    fs::read_dir(root).is_ok_and(|entries| {
        entries
            .filter_map(Result::ok)
            .any(|project| fs::metadata(project.path().join(&name)).is_ok())
    })
}

pub(super) fn transcript_leaf(id: &str) -> Option<String> {
    let name = format!("{id}.jsonl");
    (Path::new(&name).file_name() == Some(name.as_ref())).then_some(name)
}

/// Receipt evidence requires one exact, lower-case conversation ID.
pub fn unique_receipt_path(root: &Path, id: &str) -> Option<PathBuf> {
    if !hex_conversation_name(id) || id.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return None;
    }
    let mut paths = fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .map(|project| transcript_path(&project.path(), id))
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()));
    let first = paths.next()?;
    paths.next().is_none().then_some(first)
}

fn recovered(projects: &[PathBuf], prefix: &str) -> Option<Selection> {
    let prefix = prefix.to_ascii_lowercase();
    let mut newest: Option<(SystemTime, Selection)> = None;
    for entry in projects
        .iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".jsonl"))
            .filter(|id| uuid_name(id) && id.to_ascii_lowercase().starts_with(&prefix))
        else {
            continue;
        };
        let Some(modified) = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
        else {
            continue;
        };
        if newest
            .as_ref()
            .is_some_and(|(_, current)| current.session_id != id)
        {
            return None;
        }
        if newest
            .as_ref()
            .is_none_or(|(previous, _)| modified > *previous)
        {
            newest = Some((
                modified,
                Selection {
                    session_id: id.to_owned(),
                    path: entry.path(),
                },
            ));
        }
    }
    newest.map(|(_, selection)| selection)
}

fn restored_prefix(session: &str) -> Option<&str> {
    let prefix = session.get(9..)?;
    let restored = session.get(..9)?.eq_ignore_ascii_case("restored-");
    (restored && prefix.len() >= 8 && prefix.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(prefix)
}

fn valid_name(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn uuid_name(id: &str) -> bool {
    hex_conversation_name(id)
        && matches!(id.as_bytes()[14], b'1'..=b'5')
        && matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
}

pub(super) fn hex_conversation_name(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

pub struct SubmitObservation {
    pub working_dir: Vec<u16>,
    pub timestamp: f64,
    pub sibling_conversations: Vec<String>,
    pub sibling_timestamps: Vec<f64>,
}

/// A history match must still have a regular transcript at least as recent as
/// the selected conversation. Missing files leave the caller's binding alone.
pub fn correlate(
    history: &Path,
    root: &Path,
    current: &str,
    observed: &SubmitObservation,
) -> Option<String> {
    if observed.timestamp == 0.0 || !observed.timestamp.is_finite() {
        return None;
    }
    let mut file = TranscriptFile::open(history).ok()?;
    let tail = file
        .read_at(
            file.length.saturating_sub(HISTORY_TAIL_BYTES),
            HISTORY_TAIL_BYTES,
        )
        .ok()?;
    let candidate = closest(&String::from_utf8_lossy(&tail), observed)?;
    if candidate == current {
        return Some(candidate);
    }
    let projects = projects(root)?;
    let candidate_modified = newest_modified(&projects, &candidate)?;
    if newest_modified(&projects, current).is_some_and(|original| original > candidate_modified) {
        return None;
    }
    Some(candidate)
}

fn closest(tail: &str, observed: &SubmitObservation) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    for line in tail.lines() {
        let Some((timestamp, id)) = history_entry(line, &observed.working_dir) else {
            continue;
        };
        let distance = (timestamp - observed.timestamp).abs();
        if distance > HISTORY_MATCH_MS
            || observed.sibling_conversations.contains(&id)
            || observed
                .sibling_timestamps
                .iter()
                .any(|other| (timestamp - other).abs() < distance)
        {
            continue;
        }
        // The later history row wins an equal distance.
        if best
            .as_ref()
            .is_none_or(|(previous, _)| distance <= *previous)
        {
            best = Some((distance, id));
        }
    }
    best.map(|(_, id)| id)
}

fn history_entry(line: &str, cwd: &[u16]) -> Option<(f64, String)> {
    let Value::Object(row) = js_json::parse(line, 128).ok()? else {
        return None;
    };
    if text(row.get("project"))? != cwd {
        return None;
    }
    let Value::Number(timestamp) = row.get("timestamp")? else {
        return None;
    };
    let id = String::from_utf16(text(row.get("sessionId"))?).ok()?;
    (timestamp.is_finite() && valid_name(&id)).then_some((*timestamp, id))
}

fn newest_modified(projects: &[PathBuf], session: &str) -> Option<SystemTime> {
    if !valid_name(session) {
        return None;
    }
    projects
        .iter()
        .filter_map(|project| fs::metadata(transcript_path(project, session)).ok())
        .filter(fs::Metadata::is_file)
        .filter_map(|metadata| metadata.modified().ok())
        .filter(|time| *time > UNIX_EPOCH)
        .max()
}

#[cfg(test)]
mod tests;
