//! Saved launch intents carry denial evidence across Office restarts.

use crate::{
    digest,
    docker_worker_credential::hex32,
    js_json::{self, Object, Value},
};
pub mod direct_pty;
pub mod shell;
pub mod state_edit;
use reverie_core::live_sessions::SessionSubject;
use sha2::{Digest, Sha256};

pub const STATE_KEY: &str = "__providerLaunchIntentsV1";

/// Launch overrides cannot opt back into these keys through a provider registry.
pub const BLOCKED_ENVIRONMENT_KEYS: &[&str] = &[
    "PATH",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "NODE_OPTIONS",
    "REVERIE_MUX_NAME",
    "REVERIE_TMUX",
    "OPENCODE_SERVER_PASSWORD",
];

#[derive(Clone, Copy, Debug)]
pub struct InvalidLaunchHistory;

#[derive(Clone, Default)]
pub struct LaunchHistory {
    unconfirmed: bool,
    rows: Object,
}

impl LaunchHistory {
    pub fn from_json(text: Option<&str>) -> Result<Self, InvalidLaunchHistory> {
        let value = text
            .map(|text| js_json::parse(text, 8).map_err(|_| InvalidLaunchHistory))
            .transpose()?;
        Self::decode(value)
    }

    fn decode(value: Option<Value>) -> Result<Self, InvalidLaunchHistory> {
        let Some(value) = value else {
            return Ok(Self::default());
        };
        let Value::Object(mut record) = value else {
            return Err(InvalidLaunchHistory);
        };
        if record.len() != 3 || record.get("version") != Some(&Value::Number(1.0)) {
            return Err(InvalidLaunchHistory);
        }
        let unconfirmed = match text(&record, "kind").as_deref() {
            Some("unconfirmed") => true,
            Some("observed") => false,
            _ => return Err(InvalidLaunchHistory),
        };
        let Some(Value::Object(rows)) = record.remove_named("rows") else {
            return Err(InvalidLaunchHistory);
        };
        if !rows.entries().iter().all(|(id, row)| valid_row(id, row)) {
            return Err(InvalidLaunchHistory);
        }
        Ok(Self { unconfirmed, rows })
    }

    pub fn holds(&self, session: &[u16]) -> bool {
        self.unconfirmed || self.contains(session)
    }

    pub fn observed(&self) -> bool {
        !self.unconfirmed
    }

    pub fn hold(&mut self) {
        self.unconfirmed = true;
    }

    pub fn contains(&self, session: &[u16]) -> bool {
        self.rows.get_units(session).is_some()
    }

    pub fn row_json(&self, session: &[u16]) -> Option<String> {
        self.rows.get_units(session).map(row_json)
    }

    pub fn set_row(&mut self, session: Vec<u16>, wire: &str) -> Result<(), InvalidLaunchHistory> {
        let row = js_json::parse(wire, 7).map_err(|_| InvalidLaunchHistory)?;
        if !valid_row(&session, &row) {
            return Err(InvalidLaunchHistory);
        }
        self.rows.insert(session, row);
        Ok(())
    }

    pub fn remove_row(&mut self, session: &[u16]) {
        self.rows.remove(session);
    }

    /// Merge a saved observation without replacing conflicting evidence.
    /// The accepted rows renew the console's object projections.
    pub fn observe_saved(&mut self, wire: Option<&str>, backup: bool) -> Vec<(Vec<u16>, String)> {
        let Ok(saved) = Self::from_json(wire) else {
            self.hold();
            return Vec::new();
        };
        self.unconfirmed |= backup || saved.unconfirmed;
        let mut accepted = Vec::new();
        for (id, row) in saved.rows.into_entries() {
            if self
                .rows
                .get_units(&id)
                .is_some_and(|original| original != &row)
            {
                self.hold();
                continue;
            }
            accepted.push((id.clone(), row_json(&row)));
            self.rows.insert(id, row);
        }
        accepted
    }

    pub fn into_json(self) -> String {
        let mut wire = Object::default();
        let kind = if self.unconfirmed {
            "unconfirmed"
        } else {
            "observed"
        };
        wire.set("version", Value::Number(1.0));
        wire.set("kind", Value::String(kind.encode_utf16().collect()));
        wire.set("rows", Value::Object(self.rows));
        let mut output = String::new();
        js_json::stringify(&Value::Object(wire), &mut output);
        output
    }
}

fn row_json(row: &Value) -> String {
    let mut output = String::new();
    js_json::stringify(row, &mut output);
    output
}

fn valid_row(id: &[u16], row: &Value) -> bool {
    let Value::Object(row) = row else {
        return false;
    };
    row.len() == 8
        && (1..=128).contains(&id.len())
        && units(row, "sessionId") == Some(id)
        && row.get("version") == Some(&Value::Number(1.0))
        && text(row, "phase").as_deref() == Some("dispatch-intent")
        && text(row, "attemptId").is_some_and(|id| shell::valid_attempt(&id))
        && text(row, "configurationDigest").is_some_and(|digest| hex32(&digest).is_some())
        && units(row, "mode").is_some_and(|mode| (1..=128).contains(&mode.len()))
        && valid_owner(row.get("owner"))
        && valid_transport(text(row, "transport").as_deref())
}

fn valid_owner(owner: Option<&Value>) -> bool {
    match owner {
        Some(Value::Null) => true,
        Some(Value::String(owner)) => {
            owner.len() <= 1024 && String::from_utf16_lossy(owner).len() <= 1024
        }
        _ => false,
    }
}

fn valid_transport(transport: Option<&str>) -> bool {
    transport.and_then(Transport::parse).is_some()
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Transport {
    LocalPty,
    LocalMux,
    NativeOrdinary,
    ProtectedResource,
    Remote,
    Docker,
}

impl Transport {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "local-pty" => Self::LocalPty,
            "local-mux" => Self::LocalMux,
            "native-ordinary" => Self::NativeOrdinary,
            "protected-resource" => Self::ProtectedResource,
            "remote" => Self::Remote,
            "docker" => Self::Docker,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::LocalPty => "local-pty",
            Self::LocalMux => "local-mux",
            Self::NativeOrdinary => "native-ordinary",
            Self::ProtectedResource => "protected-resource",
            Self::Remote => "remote",
            Self::Docker => "docker",
        }
    }

    pub fn local(self) -> bool {
        matches!(self, Self::LocalPty | Self::LocalMux)
    }
}

/// Immutable selector facts. The writer and launcher supply live object
/// identity separately when they use an operation.
pub struct LaunchScope {
    session: Vec<u16>,
    owner: Value,
    mode: Vec<u16>,
    directory: Vec<u16>,
    transport: Transport,
    broker_socket: Option<String>,
}

impl LaunchScope {
    pub fn from_json(wire: &str) -> Option<Self> {
        let Value::Object(mut row) = js_json::parse(wire, 2).ok()? else {
            return None;
        };
        Self {
            session: units(&row, "sessionId")?.to_vec(),
            owner: row.remove_named("owner")?,
            mode: units(&row, "mode")?.to_vec(),
            directory: units(&row, "workingDir")?.to_vec(),
            transport: Transport::parse(&text(&row, "transport")?)?,
            broker_socket: text(&row, "brokerSocket"),
        }
        .checked()
    }

    /// Read the recipe fields from the live terminal that owns the selection.
    pub fn for_session(
        subject: &SessionSubject,
        transport: &str,
        broker_socket: Option<String>,
    ) -> Option<Self> {
        Self {
            session: subject.id().to_vec(),
            owner: subject.owner().map_or(Value::Null, Value::String),
            mode: subject.mode(),
            directory: subject.working_dir().unwrap_or_default().to_vec(),
            transport: Transport::parse(transport)?,
            broker_socket,
        }
        .checked()
    }

    fn checked(self) -> Option<Self> {
        ((1..=128).contains(&self.session.len())
            && (1..=128).contains(&self.mode.len())
            && valid_owner(Some(&self.owner)))
        .then_some(self)
    }

    pub fn matches_execution(&self, wire: &str) -> bool {
        self.matches_execution_as(wire, None)
    }

    pub fn matches_mux_execution(&self, wire: &str) -> bool {
        self.matches_execution_as(wire, Some("mux"))
    }

    pub fn matches_direct_pty_execution(&self, wire: &str) -> bool {
        self.matches_execution_as(wire, Some("pty"))
    }

    fn matches_execution_as(&self, wire: &str, kind: Option<&str>) -> bool {
        let Ok(Value::Object(row)) = js_json::parse(wire, 8) else {
            return false;
        };
        kind.is_none_or(|kind| text(&row, "kind").as_deref() == Some(kind))
            && units(&row, "sessionId") == Some(&self.session)
            && row.get("owner") == Some(&self.owner)
            && units(&row, "mode") == Some(&self.mode)
            && units(&row, "cwd") == Some(&self.directory)
    }

    pub fn transport(&self) -> Transport {
        self.transport
    }

    pub fn native_socket(&self) -> Option<&str> {
        self.broker_socket
            .as_deref()
            .filter(|path| crate::worker_launch::office_command::valid_worker_socket(path))
    }

    /// Equality is only a denial selector, including for a retained invalid endpoint.
    pub fn matches_retained_socket(&self, configured: &str) -> bool {
        self.transport == Transport::NativeOrdinary
            && self.broker_socket.as_deref() == Some(configured)
    }

    pub fn intent(&self, attempt: &str, recipe: &[u8; 32]) -> String {
        let mut row = Object::default();
        row.set("version", Value::Number(1.0));
        row.set("phase", string("dispatch-intent"));
        row.set("attemptId", string(attempt));
        row.set("sessionId", Value::String(self.session.clone()));
        row.set("owner", self.owner.clone());
        row.set("mode", Value::String(self.mode.clone()));
        row.set("transport", string(self.transport.label()));
        row.set("configurationDigest", string(&digest::hex(recipe)));
        let mut result = String::new();
        js_json::stringify(&Value::Object(row), &mut result);
        result
    }
}

pub fn fingerprint(wire: &str) -> [u8; 32] {
    Sha256::digest(wire).into()
}

fn string(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

fn units<'a>(record: &'a Object, key: &str) -> Option<&'a [u16]> {
    match record.get(key)? {
        Value::String(units) => Some(units),
        _ => None,
    }
}

fn text(record: &Object, key: &str) -> Option<String> {
    String::from_utf16(units(record, key)?).ok()
}

#[cfg(test)]
mod tests;
