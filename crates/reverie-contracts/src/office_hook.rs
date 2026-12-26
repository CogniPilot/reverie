//! Original Office hook JSON bytes use default Python decoding and last-key
//! wins. Matching this transport session does not grant the downstream action.
use crate::legacy_json::{self, Node, Text};
use reverie_core::ids::ProfileSessionId;
pub use reverie_core::provider_hooks::Generation;
use serde::de::value::{Error as ParseError, StrDeserializer};
use serde::{Deserialize, Serialize};

mod boxed_claude;
pub use boxed_claude::{BoxedClaudeSettings, MANAGED_CLAUDE_BRIEF, boxed_claude_settings};

pub const PATH: &str = "/api/hook-event";
pub const GENERATION_HEADER: &str = "x-reverie-hook-generation";
pub const COMPACT_FINISHED: &str = "compact_finished";
pub const CHAT_WAKE: &str = "chat_wake";
pub const CHAT_WAKE_WINDOW_SECONDS: u32 = 24 * 60 * 60;
pub const MAX_CALLBACK_BYTES: usize = 64 * 1024;
pub const MAX_SESSION_START_UNITS: usize = 1800;
pub const CHAT_SUMMARY_PATH: &str = "/api/chatrooms/turn-summary?fresh=1";

/// Event admitted by the Office callback endpoint. Admission of a report still
/// requires an authenticated transport and the original provider scope.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CallbackEvent {
    PermissionPrompt,
    ElicitationDialog,
    ElicitationComplete,
    ElicitationResponse,
    IdlePrompt,
    Stop,
    TeammateIdle,
    TaskCompleted,
    PromptSubmitted,
    CompactStarted,
    CompactFinished,
    ChatWake,
    AgentWorking,
}

impl CallbackEvent {
    pub fn parse(event: &str) -> Option<Self> {
        Self::deserialize(StrDeserializer::<ParseError>::new(event)).ok()
    }
}

pub fn validate_callback(
    event: Option<&str>,
    has_session: bool,
    valid_data: bool,
) -> Result<CallbackEvent, &'static str> {
    let event = event
        .and_then(CallbackEvent::parse)
        .ok_or("Unknown provider hook event")?;
    if !has_session {
        return Err("Hook report sessionId is required");
    }
    if !valid_data {
        return Err("Hook report data must be an object or null");
    }
    Ok(event)
}

/// An observation has no wake command. A managed poll returns one of the
/// explicit statuses already understood by the callback client.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallbackOutcome {
    Observed,
    Wake,
    Wait,
    Covered,
    Closed,
}

impl CallbackOutcome {
    pub fn parse(outcome: &str) -> Option<Self> {
        Self::deserialize(StrDeserializer::<ParseError>::new(outcome)).ok()
    }
}

#[derive(Clone, Copy, Serialize)]
pub enum ChatContextEvent {
    SessionStart,
    UserPromptSubmit,
}

impl ChatContextEvent {
    pub fn parse(event: &str) -> Option<Self> {
        match event {
            "SessionStart" => Some(Self::SessionStart),
            "UserPromptSubmit" => Some(Self::UserPromptSubmit),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionStartContext {
    hook_specific_output: SessionStart,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionStart {
    hook_event_name: Event,
    additional_context: String,
}

#[derive(Serialize, Deserialize)]
enum Event {
    SessionStart,
}

impl SessionStartContext {
    pub fn new(text: String) -> Self {
        Self {
            hook_specific_output: SessionStart {
                hook_event_name: Event::SessionStart,
                additional_context: text,
            },
        }
    }

    pub fn valid(&self) -> bool {
        let text = &self.hook_specific_output.additional_context;
        !text.trim().is_empty()
            && text.encode_utf16().count() <= MAX_SESSION_START_UNITS
            && text.chars().all(|c| !c.is_control() || c == '\n')
    }
}

pub fn session_matches(raw: &[u8], session: &ProfileSessionId) -> bool {
    let Ok(value) = legacy_json::decode_rootless_profile(raw) else {
        return false;
    };
    let Node::Object(fields) = &value.0 else {
        return false;
    };
    let key = Text("sessionId".chars().map(u32::from).collect());
    matches!(fields.get(&key).map(|value| &value.0), Some(Node::String(value)) if value.equals_ascii(session.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_callbacks_require_a_known_event_session_and_object_data() {
        for (label, event) in [
            ("stop", CallbackEvent::Stop),
            ("permission_prompt", CallbackEvent::PermissionPrompt),
            ("agent_working", CallbackEvent::AgentWorking),
            (COMPACT_FINISHED, CallbackEvent::CompactFinished),
            (CHAT_WAKE, CallbackEvent::ChatWake),
        ] {
            assert_eq!(validate_callback(Some(label), true, true), Ok(event));
            assert!(validate_callback(Some(label), false, true).is_err());
            assert!(validate_callback(Some(label), true, false).is_err());
        }
        assert!(validate_callback(Some("arbitrary"), true, true).is_err());
        assert!(validate_callback(None, true, true).is_err());
    }
}
