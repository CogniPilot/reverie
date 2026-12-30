//! Decide which exact saved records can be offered for reboot restore.
use crate::{
    js_json::{self, Object, ParseError, Value, truthy},
    native_thread::{RebootProtocol, object, parse_object},
};
use reverie_core::terminal_pane::is_clean_exit;
use std::collections::HashSet;

/// The immutable record retained by a reboot offer, including legacy fields.
pub struct OfferSnapshot {
    wire: String,
    banner: Object,
    owner: Option<Vec<u16>>,
    automatic: bool,
    unconfirmed: bool,
    conversation: Option<Vec<u16>>,
}

/// Preconditions based on the exact saved offer and the current live view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RebuildAdmission {
    Ready,
    Refused,
    OperationUnconfirmed,
    AlreadyLive,
}

impl OfferSnapshot {
    /// Capture the original JSON without projecting away unrecognized record fields.
    pub fn capture(wire: String) -> Result<(Vec<u16>, Self), ParseError> {
        // One additional object surrounds the saved record accepted by select().
        Self::checked(js_json::parse(&wire, 129)?, wire)
    }

    fn checked(value: Value, wire: String) -> Result<(Vec<u16>, Self), ParseError> {
        let Value::Object(entry) = value else {
            return Err(ParseError::Syntax);
        };
        let Some(Value::String(id)) = entry.get("sessionId") else {
            return Err(ParseError::Syntax);
        };
        let Some(state) = entry.get("state").and_then(object) else {
            return Err(ParseError::Syntax);
        };
        let owner = snapshot_owner(&entry)?;
        if !matches!(state.get("id"), Some(Value::String(saved)) if saved == id)
            || owner != snapshot_owner(state)?
            || entry.get("workingDir") != state.get("workingDir")
        {
            return Err(ParseError::Syntax);
        }
        // A pinned record with a prior pane exit can still be offered for manual restore.
        let automatic = state.get("pinned") == Some(&Value::Bool(true))
            && !state.get("paneExit").is_some_and(truthy);
        let unconfirmed = ["terminalInputHeld", "providerDispatchHeld"]
            .into_iter()
            .any(|key| state.get(key) == Some(&Value::Bool(true)));
        let conversation = match entry.get("resumeConversationId") {
            Some(Value::String(value)) => Some(value.clone()),
            _ => None,
        };
        Ok((
            id.clone(),
            Self {
                wire,
                banner: banner_fields(&entry, id),
                owner: owner.map(<[u16]>::to_vec),
                automatic,
                unconfirmed,
                conversation,
            },
        ))
    }

    pub fn banner(&self) -> Value {
        Value::Object(self.banner.clone())
    }

    pub fn wire(&self) -> &str {
        &self.wire
    }

    pub fn into_wire(self) -> String {
        self.wire
    }

    pub fn owner(&self) -> Option<&[u16]> {
        self.owner.as_deref()
    }

    pub fn workspace(&self) -> Option<&[u16]> {
        match self.banner.get("workingDir")? {
            Value::String(path) if !path.is_empty() => Some(path),
            _ => None,
        }
    }

    pub fn automatic(&self) -> bool {
        self.automatic
    }

    pub fn check_rebuild(
        &self,
        id: &[u16],
        owner_current: bool,
        live: Option<&LiveSessions>,
    ) -> RebuildAdmission {
        if !owner_current {
            return RebuildAdmission::Refused;
        }
        if self.unconfirmed {
            return RebuildAdmission::OperationUnconfirmed;
        }
        match self.conversation.as_deref() {
            Some(conversation) if live.is_some_and(|live| live.conflicts(id, conversation)) => {
                RebuildAdmission::AlreadyLive
            }
            Some(_) => RebuildAdmission::Ready,
            None => RebuildAdmission::Refused,
        }
    }
}

/// Keep the public view independent of legacy fields and saved session state.
fn banner_fields(entry: &Object, id: &[u16]) -> Object {
    let mut banner = Object::default();
    banner.set("id", Value::String(id.to_vec()));
    for key in ["name", "workingDir", "mode", "owner"] {
        if let Some(value @ (Value::String(_) | Value::Null)) = entry.get(key) {
            banner.set(key, value.clone());
        }
    }
    banner
}

fn snapshot_owner(record: &Object) -> Result<Option<&[u16]>, ParseError> {
    match record.get("owner") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(owner)) => Ok(Some(owner)),
        _ => Err(ParseError::Syntax),
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Rejection {
    WrongRecord,
    Ended,
    NoPid,
    CleanExit,
    RespawnBlocked,
    Remote,
    UnsupportedRuntime,
    MissingWorkspace,
    WorkspaceMissing,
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
            Self::WorkspaceMissing => "workspace-missing",
        }
    }
}

/// The original saved record, kept across the trusted registry observation.
pub struct SavedOfferCandidate(Object);

impl SavedOfferCandidate {
    pub fn parse(wire: &str) -> Result<Self, ParseError> {
        parse_object(wire).map(Self)
    }

    pub fn mode(&self) -> Option<&[u16]> {
        match self.0.get("mode") {
            None | Some(Value::Null) => None,
            Some(Value::String(mode)) => Some(mode),
            // Invalid legacy modes have no stock protocol.
            Some(_) => Some(&[]),
        }
    }

    pub fn effective_mode(&self) -> Vec<u16> {
        self.mode()
            .map_or_else(|| "claude".encode_utf16().collect(), <[u16]>::to_vec)
    }

    /// Observing a live conversation needs the active codec only. This
    /// neither requests a launch nor depends on permission to launch again.
    pub fn occupied_thread(
        &self,
        id: &[u16],
        protocol: &RebootProtocol,
    ) -> Result<Option<Vec<u16>>, ParseError> {
        if !matches!(self.0.get("id"), Some(Value::String(saved)) if saved == id) {
            return Err(ParseError::Syntax);
        }
        let Some(profile) = protocol.profile else {
            return Ok(None);
        };
        match profile.read_from(&self.0) {
            Some(Value::String(target)) if !target.is_empty() => Ok(Some(target.clone())),
            Some(Value::String(_)) | None => Ok(None),
            _ => Err(ParseError::Syntax),
        }
    }

    pub fn select(
        self,
        id: &[u16],
        protocol: &RebootProtocol,
        allow_missing_pid: bool,
    ) -> Result<OfferSnapshot, Rejection> {
        let record = self.0;
        eligible(id, &record, allow_missing_pid)?;
        let Some((_, Value::String(target))) = protocol.select(&record) else {
            return Err(Rejection::UnsupportedRuntime);
        };
        let target = target.clone();
        let Some(Value::String(working_dir)) =
            record.get("workingDir").filter(|value| truthy(value))
        else {
            return Err(Rejection::MissingWorkspace);
        };
        let working_dir = working_dir.clone();
        offer_snapshot(id, record, working_dir, target)
    }
}

fn offer_snapshot(
    id: &[u16],
    record: Object,
    working_dir: Vec<u16>,
    target: Vec<u16>,
) -> Result<OfferSnapshot, Rejection> {
    let mut offer = Object::default();
    offer.set("sessionId", Value::String(id.to_vec()));
    if let Some(name) = record.get("name") {
        offer.set("name", name.clone());
    }
    offer.set("workingDir", Value::String(working_dir));
    if let Some(owner) = record.get("owner") {
        offer.set("owner", owner.clone());
    }
    let mode = record
        .get("mode")
        .filter(|value| !matches!(value, Value::Null))
        .cloned()
        .unwrap_or_else(|| Value::String("claude".encode_utf16().collect()));
    offer.set("mode", mode);
    offer.set("resumeConversationId", Value::String(target));
    offer.set("state", Value::Object(record));
    let mut wire = String::new();
    let value = Value::Object(offer);
    js_json::stringify(&value, &mut wire);
    OfferSnapshot::checked(value, wire)
        .map(|(_, snapshot)| snapshot)
        .map_err(|_| Rejection::WrongRecord)
}

/// The current panes observed before spending a restore plan. A conflict
/// refuses the offer without authorizing or mutating either pane.
pub struct LiveSessions {
    sessions: HashSet<Vec<u16>>,
    conversations: HashSet<Vec<u16>>,
}

impl LiveSessions {
    pub fn observed(sessions: Vec<Vec<u16>>, conversations: Vec<Vec<u16>>) -> Self {
        Self {
            sessions: sessions.into_iter().collect(),
            conversations: conversations.into_iter().collect(),
        }
    }

    pub fn conflicts(&self, session: &[u16], conversation: &[u16]) -> bool {
        self.sessions.contains(session) || self.conversations.contains(conversation)
    }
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
    pub booted_at: Option<f64>,
    pub newest_persisted_activity_at: Option<f64>,
}

impl Evidence {
    /// A missing pane only warrants an offer when boot time corroborates it.
    pub fn suggests_reboot(self) -> bool {
        let (Some(boot), Some(last)) = (self.booted_at, self.newest_persisted_activity_at) else {
            return false;
        };
        self.live_pane_count == 0.0
            && self.dead_session_count.is_finite()
            && self.dead_session_count >= 1.0
            && last > 0.0
            && boot.is_finite()
            && boot > last
    }
}

#[cfg(test)]
mod tests {
    use super::{Evidence, LiveSessions, OfferSnapshot, RebuildAdmission};

    #[test]
    fn reboot_requires_empty_mux_dead_sessions_and_boot_after_all_activity() {
        let observed = |live, dead, boot, activity| {
            Evidence {
                live_pane_count: live,
                dead_session_count: dead,
                booted_at: boot,
                newest_persisted_activity_at: activity,
            }
            .suggests_reboot()
        };
        assert!(observed(0.0, 2.0, Some(20.0), Some(19.0)));
        assert!(!observed(1.0, 2.0, Some(20.0), Some(19.0)));
        assert!(!observed(0.0, 0.0, Some(20.0), Some(19.0)));
        for start in [None, Some(17.0), Some(19.0), Some(f64::INFINITY)] {
            assert!(!observed(0.0, 2.0, start, Some(19.0)));
        }
        for activity in [None, Some(0.0), Some(f64::NAN)] {
            assert!(!observed(0.0, 2.0, Some(20.0), activity));
        }
    }

    #[test]
    fn reboot_workspace_must_match_the_record_used_for_launch() {
        let wire =
            r#"{"sessionId":"s","workingDir":"/shown","state":{"id":"s","workingDir":"/used"}}"#;
        assert!(OfferSnapshot::capture(wire.into()).is_err());
        let (_, entry) = OfferSnapshot::capture(wire.replace("/used", "/shown")).unwrap();
        assert_eq!(
            entry.workspace(),
            Some("/shown".encode_utf16().collect::<Vec<_>>().as_slice())
        );
    }

    #[test]
    fn held_rebuild_uses_the_saved_hold_and_the_current_owner() {
        let (id, entry) = OfferSnapshot::capture(
            r#"{"sessionId":"s","resumeConversationId":"thread","state":{"id":"s","providerDispatchHeld":true}}"#
                .into(),
        )
        .unwrap();
        let live = LiveSessions::observed(vec![id.clone()], Vec::new());
        assert_eq!(
            entry.check_rebuild(&id, false, Some(&live)),
            RebuildAdmission::Refused
        );
        assert_eq!(
            entry.check_rebuild(&id, true, Some(&live)),
            RebuildAdmission::OperationUnconfirmed
        );
    }

    #[test]
    fn live_conflicts_use_the_saved_conversation_without_coercing_legacy_flags() {
        let (id, entry) = OfferSnapshot::capture(
            r#"{"sessionId":"s","resumeConversationId":"thread","state":{"id":"s","terminalInputHeld":"true"}}"#
                .into(),
        )
        .unwrap();
        let live = LiveSessions::observed(Vec::new(), vec!["thread".encode_utf16().collect()]);
        assert_eq!(
            entry.check_rebuild(&id, true, None),
            RebuildAdmission::Ready
        );
        assert_eq!(
            entry.check_rebuild(&id, true, Some(&live)),
            RebuildAdmission::AlreadyLive
        );
    }
}
