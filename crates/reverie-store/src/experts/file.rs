//! Custody of `experts.json`: one checked read, one checked write, and the first seeding.
use super::{Error, Refusal, State, modes::Modes, transitions};
use crate::{
    audit_line,
    error::{Result, StoreError, StoreFault, finalized},
    main_state,
    private_document::{Document, Edit},
    private_fs::{Directory, owned_stamp},
};
use reverie_contracts::js_json::{self, Object, Value, quote};
use std::{fs, io::Read, path::Path, time::Duration};

const DOCUMENT: Document<'static> = Document {
    name: "experts.json",
    lock: "experts.json.lock",
    temporary: ".experts-",
    bound: main_state::MAX_BYTES,
    stamp: owned_stamp,
};
const WAIT: Duration = Duration::from_secs(2);
/// At most this many templates, seeded or saved.
pub(super) const MAX_TEMPLATES: usize = 100;
const MAX_SEED_BYTES: u64 = 1024 * 1024;
const MAX_AUDIT_BYTES: usize = 64 * 1024;

/// The state as it is on disk. A missing file is seeded from `seed` and written when that gives
/// any template, as the console's first read does.
pub fn read(root: &Path, seed: Option<&Path>, now: f64) -> std::result::Result<State, Error> {
    let modes = Modes::installed(root);
    let snapshot = DOCUMENT.read_from(Directory::open_owner_writable(root)?)?;
    if let Some(bytes) = snapshot.existing() {
        return State::parse(bytes, modes);
    }
    DOCUMENT.update_from(Directory::open_owner_writable(root)?, WAIT, |current| {
        if let Some(bytes) = current.existing() {
            return Ok(Edit::Keep(State::parse(bytes, modes)));
        }
        let state = seeded(seed, now, modes);
        Ok(if state.templates().is_empty() {
            Edit::Keep(Ok(state))
        } else {
            Edit::Replace(state.encode(), Ok(state))
        })
    })?
}

/// Change the state under the store's lock. The change sees the state on disk (seeded when the
/// file is missing), and its result is written only when the console's schema and its rules for
/// retained hires accept it. A refusal leaves the file as it was.
pub fn update<T>(
    root: &Path,
    seed: Option<&Path>,
    now: f64,
    change: impl FnOnce(&mut State) -> std::result::Result<T, Refusal>,
) -> std::result::Result<T, Error> {
    let modes = Modes::installed(root);
    DOCUMENT.update_from(Directory::open_owner_writable(root)?, WAIT, |current| {
        let before = match current.existing() {
            Some(bytes) => State::parse(bytes, modes),
            None => Ok(seeded(seed, now, modes)),
        };
        Ok(match before.and_then(|before| changed(before, change)) {
            Ok((next, value)) => Edit::Replace(next.encode(), Ok(value)),
            Err(error) => Edit::Keep(Err(error)),
        })
    })?
}

pub(super) fn changed<T>(
    before: State,
    change: impl FnOnce(&mut State) -> std::result::Result<T, Refusal>,
) -> std::result::Result<(State, T), Error> {
    let mut next = before.clone();
    let value = change(&mut next)?;
    if !next.accepted() {
        return Err(Error::Unwritable);
    }
    transitions::validate(&before.document, &next.document)?;
    Ok((next, value))
}

/// Replace the state the console's hiring code read with the one it made of it. `expected` is
/// the text `State::text` gave that reader and `next` the whole state it wants written. Under the
/// store's lock the state on disk is read again: when it is no longer `expected`, nothing is
/// written and the answer is `false`, so the caller reads again and repeats its change. The new
/// state is written only when the console's schema and its rules for retained hires accept it.
pub fn replace(
    root: &Path,
    seed: Option<&Path>,
    now: f64,
    expected: &str,
    next: &str,
) -> std::result::Result<bool, Error> {
    let modes = Modes::installed(root);
    DOCUMENT.update_from(Directory::open_owner_writable(root)?, WAIT, |current| {
        let before = match current.existing() {
            Some(bytes) => State::parse(bytes, modes),
            None => Ok(seeded(seed, now, modes)),
        };
        Ok(
            match before.and_then(|before| replaced(&before, expected, next)) {
                Ok(Some(next)) => Edit::Replace(next.encode(), Ok(true)),
                Ok(None) => Edit::Keep(Ok(false)),
                Err(error) => Edit::Keep(Err(error)),
            },
        )
    })?
}

fn replaced(
    before: &State,
    expected: &str,
    next: &str,
) -> std::result::Result<Option<State>, Error> {
    if before.text() != expected {
        return Ok(None);
    }
    let next = before.with_document(next).ok_or(Error::Unwritable)?;
    if !next.accepted() {
        return Err(Error::Unwritable);
    }
    transitions::validate(&before.document, &next.document)?;
    Ok(Some(next))
}

/// The templates of the seed directory's `.json` files, in name order. A file that is not a valid
/// template is skipped.
fn seeded(seed: Option<&Path>, now: f64, modes: Modes) -> State {
    let mut state = State::empty(modes);
    let mut names: Vec<String> = seed
        .and_then(|directory| fs::read_dir(directory).ok())
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".json"))
        .collect();
    names.sort_by_cached_key(|name| name.encode_utf16().collect::<Vec<_>>());
    for name in names {
        if state.templates().len() >= MAX_TEMPLATES {
            break;
        }
        if let Some((id, body)) = seed.and_then(|directory| seed_file(directory, &name)) {
            state.seed(&id, &body, now);
        }
    }
    state
}

/// One seed file: its template id (the file's own `id`, or its name) and its body under that id.
fn seed_file(directory: &Path, name: &str) -> Option<(String, Value)> {
    let mut bytes = Vec::new();
    fs::File::open(directory.join(name))
        .ok()?
        .take(MAX_SEED_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_SEED_BYTES {
        return None;
    }
    let Value::Object(mut body) = js_json::parse(&String::from_utf8_lossy(&bytes), 64).ok()? else {
        return None;
    };
    let id = match body.get("id") {
        Some(Value::String(id)) => String::from_utf16(id).ok()?,
        _ => name.strip_suffix(".json")?.to_owned(),
    };
    body.set("id", Value::String(id.encode_utf16().collect()));
    Some((id, Value::Object(body)))
}

/// The ids of the sessions the Office has saved. This is the saved view: a session that ended
/// since the last save is still listed, and one created since is not.
pub struct SavedSessions(Option<Object>);

impl SavedSessions {
    pub fn contains(&self, id: &[u16]) -> bool {
        self.0
            .as_ref()
            .is_some_and(|sessions| sessions.get_units(id).is_some())
    }
}

pub fn saved_sessions(root: &Path) -> Result<SavedSessions> {
    main_state::sessions(root).map(SavedSessions)
}

/// The shortest prefix the console resolves a session by.
const MIN_SESSION_PREFIX: usize = 8;
const MAX_SESSION_HINT: usize = 100;

impl SavedSessions {
    /// The saved session a caller's `X-Reverie-Parent-Session` names, as the console resolves the
    /// hint: the exact id, or the one id it is a prefix of (eight characters at least), and only
    /// a session of the primary owner's company. This is the saved view, not the live table.
    pub fn resolve(&self, hint: &str) -> Option<String> {
        let hint: Vec<u16> = hint.trim().encode_utf16().collect();
        if hint.is_empty() || hint.len() > MAX_SESSION_HINT {
            return None;
        }
        let sessions = self.0.as_ref()?;
        let (id, session) = match sessions.get_units(&hint) {
            Some(session) => (hint.as_slice(), session),
            None if hint.len() >= MIN_SESSION_PREFIX => {
                let mut matching = sessions
                    .entries()
                    .iter()
                    .filter(|(id, _)| id.starts_with(&hint));
                let (id, session) = matching.next()?;
                if matching.next().is_some() {
                    return None;
                }
                (id.as_slice(), session)
            }
            None => return None,
        };
        let unowned = match session {
            Value::Object(session) => matches!(session.get("owner"), None | Some(Value::Null)),
            _ => false,
        };
        if unowned {
            String::from_utf16(id).ok()
        } else {
            None
        }
    }
}

/// One line of the owner audit log, with the console's fields in its order: `ts`, `admin`,
/// `action`, `target` and `detail`. The console also records the caller's address.
pub fn audit(
    root: &Path,
    now: u64,
    admin: &str,
    action: &str,
    target: Option<&str>,
    detail: Option<&Value>,
) -> Result<()> {
    let text = |value: &str| value.encode_utf16().collect::<Vec<_>>();
    let mut line = format!(r#"{{"ts":{now},"admin":"#);
    quote(&mut line, &text(admin));
    line.push_str(r#","action":"#);
    quote(&mut line, &text(action));
    if let Some(target) = target {
        line.push_str(r#","target":"#);
        quote(&mut line, &text(target));
    }
    if let Some(detail) = detail {
        line.push_str(r#","detail":"#);
        js_json::stringify(detail, &mut line);
    }
    line.push_str("}\n");
    if line.len() > MAX_AUDIT_BYTES {
        return Err(StoreError::Refused(StoreFault::StoreBound));
    }
    let directory = Directory::open_owner_writable(root)?;
    let written = audit_line::append(&directory, "admin-audit.jsonl", line.as_bytes());
    finalized(finalized(written, directory.check()), directory.close())
}
