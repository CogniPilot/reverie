//! Decide which exact saved records can be offered for reboot restore.
use crate::{
    js_json::{Object, ParseError, Value, truthy},
    native_thread::{RebootProtocol, object, parse_object},
};
use reverie_core::terminal_pane::is_clean_exit;

pub enum Selection {
    Offer {
        working_dir: Vec<u16>,
        target: Vec<u16>,
    },
    Skip(Rejection),
}

pub enum Rejection {
    WrongRecord,
    Ended,
    NoPid,
    CleanExit,
    RespawnBlocked,
    Remote,
    UnsupportedRuntime,
    MissingWorkspace,
}

impl Rejection {
    pub fn label(self) -> &'static str {
        match self {
            Self::WrongRecord => "no-persisted-record",
            Self::Ended => "intentionally-ended",
            Self::NoPid => "not-running",
            Self::CleanExit => "agent-exited",
            Self::RespawnBlocked => "respawn-blocked",
            Self::Remote => "remote-or-docker",
            Self::UnsupportedRuntime => "unsupported-mode",
            Self::MissingWorkspace => "no-working-dir",
        }
    }
}

pub fn select(
    id: &[u16],
    record: &str,
    protocol: &RebootProtocol,
    allow_missing_pid: bool,
) -> Result<Selection, ParseError> {
    let record = parse_object(record)?;
    if let Err(reason) = eligible(id, &record, allow_missing_pid) {
        return Ok(Selection::Skip(reason));
    }
    let Some((_, Value::String(target))) = protocol.select(&record) else {
        return Ok(Selection::Skip(Rejection::UnsupportedRuntime));
    };
    let Some(Value::String(working_dir)) = record.get("workingDir").filter(|value| truthy(value))
    else {
        return Ok(Selection::Skip(Rejection::MissingWorkspace));
    };
    Ok(Selection::Offer {
        working_dir: working_dir.clone(),
        target: target.clone(),
    })
}

fn eligible(id: &[u16], record: &Object, allow_missing_pid: bool) -> Result<(), Rejection> {
    if !matches!(record.get("id"), Some(Value::String(saved)) if saved == id) {
        return Err(Rejection::WrongRecord);
    }
    let restorable = matches!(record.get("status"), Some(Value::String(status))
        if ["idle", "busy", "error"].into_iter().any(|allowed| allowed.encode_utf16().eq(status.iter().copied())));
    if !restorable {
        return Err(Rejection::Ended);
    }
    if !allow_missing_pid && matches!(record.get("pid"), None | Some(Value::Null)) {
        return Err(Rejection::NoPid);
    }
    if record
        .get("paneExit")
        .and_then(object)
        .is_some_and(clean_exit)
    {
        return Err(Rejection::CleanExit);
    }
    if record.get("respawnBlocked") == Some(&Value::Bool(true)) {
        return Err(Rejection::RespawnBlocked);
    }
    if ["remote", "docker"]
        .iter()
        .any(|key| record.get(key).is_some_and(truthy))
    {
        return Err(Rejection::Remote);
    }
    Ok(())
}

fn clean_exit(exit: &Object) -> bool {
    let status = match exit.get("status") {
        Some(Value::Number(number)) => Some(*number),
        _ => None,
    };
    is_clean_exit(status, exit.get("signal").is_some())
}

pub struct Evidence {
    pub live_pane_count: f64,
    pub dead_session_count: f64,
    pub uptime_seconds: f64,
    pub init_started_at: Option<f64>,
    pub newest_persisted_activity_at: f64,
    pub now: f64,
}

impl Evidence {
    /// A missing pane only warrants an offer when boot time corroborates it.
    pub fn suggests_reboot(self) -> bool {
        let booted_at = self
            .init_started_at
            .unwrap_or(self.now - self.uptime_seconds * 1000.0);
        self.dead_session_count > 0.0
            && self.live_pane_count <= 0.0
            && self.newest_persisted_activity_at > 0.0
            && booted_at > self.newest_persisted_activity_at
    }
}
