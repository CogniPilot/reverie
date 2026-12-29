//! Edits of the existing Office launch history and its associated session row.
mod absent;
pub use absent::{AbsentLaptop, clear_absent};

use super::{InvalidLaunchHistory, LaunchHistory, STATE_KEY, text, units, valid_row};
use crate::{
    docker_worker_credential::hex32,
    js_json::{self, Object, Value},
};

/// A plain snapshot can retain additional denials after a failed preparation.
/// Only a checked edit of the selected row may replace or remove a denial.
pub fn retained_history(
    state: &str,
    previous: &LaunchHistory,
    selected: Option<&[u16]>,
) -> Result<LaunchHistory, InvalidLaunchHistory> {
    let next = LaunchHistory::from_json(Members::read(state)?.named(STATE_KEY)?)?;
    require(previous.observed() || !next.observed())?;
    require(previous.rows.entries().iter().all(|(id, value)| {
        Some(id.as_slice()) == selected || next.rows.get_units(id) == Some(value)
    }))?;
    Ok(next)
}

/// Saved evidence for one session. Callers still have to prove live custody.
pub struct SavedProviderSession {
    pub session: Object,
    pub launch_held: bool,
    pub local_shell_intent: Option<SavedShellIntent>,
}

pub struct SavedShellIntent {
    pub wire: String,
    pub attempt: String,
    pub recipe: [u8; 32],
}

/// Read just the selected session and launch history. Keep unrelated session
/// names and values opaque, including historical JavaScript strings.
pub fn read_session(
    base: &str,
    id: &[u16],
) -> Result<Option<SavedProviderSession>, InvalidLaunchHistory> {
    let state = Members::read(base)?;
    let Some(sessions) = state.named("sessions")? else {
        return Ok(None);
    };
    let Some(row) = Members::read(sessions)?.member(id)? else {
        return Ok(None);
    };
    let Value::Object(session) = js_json::parse(row, 128).map_err(|_| InvalidLaunchHistory)? else {
        return Err(InvalidLaunchHistory);
    };
    require(units(&session, "id") == Some(id))?;
    let history = state.named(STATE_KEY).and_then(LaunchHistory::from_json);
    let launch_held = history.as_ref().map_or(true, |history| history.holds(id));
    let local_shell_intent = history
        .ok()
        .and_then(|history| shell_intent(&history, id, &session));
    Ok(Some(SavedProviderSession {
        session,
        launch_held,
        local_shell_intent,
    }))
}

fn shell_intent(history: &LaunchHistory, id: &[u16], session: &Object) -> Option<SavedShellIntent> {
    if history.unconfirmed {
        return None;
    }
    let value = history.rows.get_units(id)?;
    let Value::Object(row) = value else {
        return None;
    };
    let owner = session.get("owner").unwrap_or(&Value::Null);
    if row.get("owner") != Some(owner)
        || row.get("mode") != session.get("mode")
        || text(row, "mode").as_deref() != Some("shell")
        || text(row, "transport").as_deref() != Some("local-mux")
    {
        return None;
    }
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    Some(SavedShellIntent {
        wire,
        attempt: text(row, "attemptId")?,
        recipe: hex32(&text(row, "configurationDigest")?)?,
    })
}

/// The caller supplies the authorized original receipt and any replacement
/// snapshot. Applying the edit yields bytes suitable for the canonical writer.
pub enum Change<'a> {
    Launch { intent: &'a str, snapshot: &'a str },
    RetireUnused { restore: Option<&'a str> },
    RetireStopped { snapshot: &'a str },
    RetireStarted { snapshot: &'a str },
}

pub fn project(
    base: &str,
    id: &[u16],
    previous: Option<&str>,
    change: Change<'_>,
) -> Result<String, InvalidLaunchHistory> {
    let state = Members::read(base)?;
    let mut history = LaunchHistory::from_json(state.named(STATE_KEY)?)?;
    let original = previous.map(|row| intent(id, row)).transpose()?;
    require(!history.unconfirmed && history.rows.get_units(id) == original.as_ref())?;
    let (next, snapshot) = replacements(id, original.as_ref(), change)?;
    let binding = next.as_ref().or(original.as_ref());
    let sessions = snapshot
        .map(|snapshot| project_sessions(&state, id, snapshot, binding))
        .transpose()?;
    match next {
        Some(value) => history.rows.insert(id.to_vec(), value),
        None => {
            history.rows.remove(id);
        }
    }
    assemble(state, sessions, history)
}

fn assemble(
    state: Members<'_>,
    sessions: Option<String>,
    history: LaunchHistory,
) -> Result<String, InvalidLaunchHistory> {
    let history = history.into_json();
    let mut state = Members(state.0);
    if let Some(sessions) = sessions.as_deref() {
        state.set("sessions".encode_utf16().collect(), sessions)?;
    }
    state.set(STATE_KEY.encode_utf16().collect(), &history)?;
    Ok(state.encode())
}

fn replacements<'a>(
    id: &[u16],
    original: Option<&Value>,
    change: Change<'a>,
) -> Result<(Option<Value>, Option<&'a str>), InvalidLaunchHistory> {
    match change {
        Change::Launch {
            intent: row,
            snapshot,
        } => {
            let row = intent(id, row)?;
            require(original != Some(&row))?;
            Ok((Some(row), Some(snapshot)))
        }
        Change::RetireUnused { restore } => {
            let restored = restore.map(|row| intent(id, row)).transpose()?;
            require(original.is_some() && original != restored.as_ref())?;
            Ok((restored, None))
        }
        Change::RetireStopped { snapshot } => {
            if let Some(Value::Object(row)) = original {
                require(text(row, "transport").as_deref() == Some("native-ordinary"))?;
            }
            Ok((None, Some(snapshot)))
        }
        Change::RetireStarted { snapshot } => {
            require(original.is_some())?;
            Ok((None, Some(snapshot)))
        }
    }
}

fn intent(id: &[u16], wire: &str) -> Result<Value, InvalidLaunchHistory> {
    let value = js_json::parse(wire, 2).map_err(|_| InvalidLaunchHistory)?;
    require(valid_row(id, &value))?;
    Ok(value)
}

fn project_sessions(
    state: &Members<'_>,
    id: &[u16],
    snapshot: &str,
    binding: Option<&Value>,
) -> Result<String, InvalidLaunchHistory> {
    let observed = Members::read(snapshot)?;
    require(observed.field("id")? == Some(Value::String(id.to_vec())))?;
    if let Some(Value::Object(binding)) = binding {
        let owner = observed.field("owner")?.unwrap_or(Value::Null);
        let mode = observed.field("mode")?;
        let mode = mode.as_ref().and_then(|value| match value {
            Value::String(value) => Some(value.as_slice()),
            _ => None,
        });
        require(binding.get("owner") == Some(&owner) && mode == units(binding, "mode"))?;
    }
    let original = state.named("sessions")?.ok_or(InvalidLaunchHistory)?;
    let mut sessions = Members::read(original)?;
    sessions.set(id.to_vec(), snapshot)?;
    Ok(sessions.encode())
}

struct Members<'a>(Vec<(Vec<u16>, &'a str)>);

impl<'a> Members<'a> {
    fn read(wire: &'a str) -> Result<Self, InvalidLaunchHistory> {
        js_json::raw_members(wire)
            .map(Self)
            .map_err(|_| InvalidLaunchHistory)
    }

    fn named(&self, key: &str) -> Result<Option<&'a str>, InvalidLaunchHistory> {
        let key: Vec<_> = key.encode_utf16().collect();
        self.member(&key)
    }

    fn member(&self, key: &[u16]) -> Result<Option<&'a str>, InvalidLaunchHistory> {
        let mut values = self.0.iter().filter(|(name, _)| name == key);
        let value = values.next().map(|(_, value)| *value);
        require(values.next().is_none())?;
        Ok(value)
    }

    fn field(&self, key: &str) -> Result<Option<Value>, InvalidLaunchHistory> {
        self.named(key)?
            .map(|wire| js_json::parse(wire, 0).map_err(|_| InvalidLaunchHistory))
            .transpose()
    }

    fn set(&mut self, key: Vec<u16>, value: &'a str) -> Result<(), InvalidLaunchHistory> {
        let mut existing = self.0.iter_mut().filter(|(name, _)| *name == key);
        if let Some((_, member)) = existing.next() {
            require(existing.next().is_none())?;
            *member = value;
        } else {
            self.0.push((key, value));
        }
        Ok(())
    }

    fn encode(mut self) -> String {
        self.0
            .sort_by_key(|(key, _)| js_json::array_index(key).unwrap_or(u32::MAX));
        let mut output = String::from("{");
        for (position, (key, value)) in self.0.into_iter().enumerate() {
            if position > 0 {
                output.push(',');
            }
            js_json::quote(&mut output, &key);
            output.push(':');
            output.push_str(value);
        }
        output.push('}');
        output
    }
}

fn require(condition: bool) -> Result<(), InvalidLaunchHistory> {
    condition.then_some(()).ok_or(InvalidLaunchHistory)
}

#[cfg(test)]
mod tests;
