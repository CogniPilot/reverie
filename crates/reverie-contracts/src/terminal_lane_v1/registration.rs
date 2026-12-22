//! Which registration of a session a document speaks of.
//!
//! The owner's [`Generation`] on a frame orders that frame against the others on its lane and
//! nothing more: it advances for any change the console may have observed, so it cannot say
//! whether one particular session is still the one a caller looked at.
//!
//! Each session therefore has a generation of its own. It starts at one when the owner first
//! registers the session id and advances every time the pane behind that id is replaced: a
//! create after a kill, a respawned pane, a pane adopted at reconciliation in place of one
//! that died. It never goes back, also not when the id is removed and registered again
//! within one owner process, so a [`Registration`] names one pane for good.
//!
//! Every document about one session carries its [`Registration`]. A command that acts on a
//! session names the registration its caller read. The owner refuses it with
//! [`Refusal::REPLACED`] when that is no longer the session's registration, so an effect
//! prepared against one pane never reaches its successor.
use super::Refusal;
use reverie_core::revision::Generation;
use serde::{Deserialize, Serialize};

/// A session id as the console assigns it: a UUID, or `restored-` and a tmux name for a
/// session the owner discovered. Bounded, and free of control characters.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct SessionId(String);

impl SessionId {
    pub const MAX_BYTES: usize = 128;

    pub fn parse(id: &str) -> Option<Self> {
        (!id.is_empty() && id.len() <= Self::MAX_BYTES && !id.chars().any(char::is_control))
            .then(|| Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SessionId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::parse(&id).ok_or("terminal session id")
    }
}

impl From<SessionId> for String {
    fn from(id: SessionId) -> Self {
        id.0
    }
}

/// One registration of one session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Registration {
    pub session_id: SessionId,
    pub generation: Generation,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegistrationWire {
    session_id: SessionId,
    generation: u64,
}

impl Serialize for Registration {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RegistrationWire {
            session_id: self.session_id.clone(),
            generation: self.generation.get(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Registration {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = RegistrationWire::deserialize(deserializer)?;
        Ok(Self {
            session_id: wire.session_id,
            generation: Generation::try_new(wire.generation)
                .map_err(|_| serde::de::Error::custom("terminal session generation"))?,
        })
    }
}

impl Registration {
    /// Whether a command prepared against `self` may act on the session's `current`
    /// registration, and the refusal when it may not.
    pub fn admits(&self, current: Option<&Self>) -> Result<(), Refusal> {
        if current == Some(self) {
            Ok(())
        } else {
            Err(Refusal::REPLACED)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(id: &str, generation: u64) -> Registration {
        Registration {
            session_id: SessionId::parse(id).unwrap(),
            generation: Generation::try_new(generation).unwrap(),
        }
    }

    #[test]
    fn a_registration_names_one_pane_of_one_session_on_the_wire() {
        let first = registration("0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e", 1);
        assert_eq!(
            serde_json::to_string(&first).unwrap(),
            r#"{"sessionId":"0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e","generation":1}"#
        );
        assert_eq!(
            serde_json::from_str::<Registration>(
                r#"{"sessionId":"restored-reverie-ab12","generation":7}"#
            )
            .unwrap(),
            registration("restored-reverie-ab12", 7)
        );
        for unsound in [
            r#"{"sessionId":"a","generation":0}"#,
            r#"{"sessionId":"","generation":1}"#,
            r#"{"sessionId":"a\nb","generation":1}"#,
            r#"{"sessionId":"a","generation":1,"muxName":"reverie-ab"}"#,
            r#"{"sessionId":"a"}"#,
        ] {
            assert!(
                serde_json::from_str::<Registration>(unsound).is_err(),
                "{unsound}"
            );
        }
        assert!(SessionId::parse(&"a".repeat(SessionId::MAX_BYTES)).is_some());
        assert!(SessionId::parse(&"a".repeat(SessionId::MAX_BYTES + 1)).is_none());
    }

    #[test]
    fn a_command_reaches_only_the_registration_its_caller_read() {
        let read = registration("a", 2);
        assert_eq!(read.admits(Some(&registration("a", 2))), Ok(()));
        // The pane was replaced, the session is gone, or the caller named another session.
        for current in [
            Some(registration("a", 3)),
            Some(registration("a", 1)),
            Some(registration("b", 2)),
            None,
        ] {
            let refused = read.admits(current.as_ref()).unwrap_err();
            assert_eq!(
                (refused.status(), refused.error()),
                (409, "Terminal session was replaced")
            );
        }
    }
}
