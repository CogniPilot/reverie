//! Definitive legacy laptop replies for an already issued owner stop.
use serde_json::{Map, Value};

#[derive(Debug, PartialEq, Eq)]
pub enum OwnerStopReply {
    Stopped,
    Refused(Option<String>),
    Unknown,
}

impl OwnerStopReply {
    pub fn decode(raw: &str, session_id: &str, fence: &str) -> Self {
        let Some(fields) = reply(raw, "stop-agent", session_id, fence) else {
            return Self::Unknown;
        };
        if fields.get("dispatched").and_then(Value::as_bool) == Some(false)
            && compatible_flag(&fields, "stopped", false)
            && compatible_flag(&fields, "success", false)
        {
            return Self::Refused(
                fields
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
        }
        if fields.get("stopped").and_then(Value::as_bool) == Some(true)
            && compatible_flag(&fields, "dispatched", true)
            && compatible_flag(&fields, "success", true)
        {
            Self::Stopped
        } else {
            Self::Unknown
        }
    }
}

pub fn owner_stop_settlement(raw: &str, session_id: &str, fence: &str) -> Option<bool> {
    let fields = reply(raw, "settle-stop", session_id, fence)?;
    if !compatible_flag(&fields, "success", true) {
        return None;
    }
    fields.get("signalled").and_then(Value::as_bool)
}

fn reply(raw: &str, action: &str, session_id: &str, fence: &str) -> Option<Map<String, Value>> {
    let Value::Object(fields) = serde_json::from_str(raw).ok()? else {
        return None;
    };
    [
        ("action", action),
        ("sessionId", session_id),
        ("fence", fence),
    ]
    .into_iter()
    .all(|(key, expected)| {
        fields
            .get(key)
            .is_none_or(|observed| observed.as_str() == Some(expected))
    })
    .then_some(fields)
}

fn compatible_flag(fields: &Map<String, Value>, key: &str, expected: bool) -> bool {
    fields
        .get(key)
        .is_none_or(|observed| observed.as_bool() == Some(expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_accepts_the_legacy_completion_and_pre_dispatch_refusal() {
        assert_eq!(
            OwnerStopReply::decode(r#"{"stopped":true}"#, "session", "original"),
            OwnerStopReply::Stopped,
        );
        assert_eq!(
            OwnerStopReply::decode(
                r#"{"action":"stop-agent","success":false,"dispatched":false,"error":"Unavailable"}"#,
                "session",
                "original",
            ),
            OwnerStopReply::Refused(Some("Unavailable".to_owned())),
        );
    }

    #[test]
    fn an_incomplete_contradictory_or_foreign_reply_cannot_clear_the_stop() {
        for raw in [
            "null",
            "{}",
            r#"{"stopped":"true"}"#,
            r#"{"success":true,"dispatched":true,"paneDead":true}"#,
            r#"{"stopped":true,"dispatched":false}"#,
            r#"{"success":false,"stopped":true}"#,
            r#"{"action":"settle-stop","stopped":true}"#,
            r#"{"sessionId":"other","stopped":true}"#,
            r#"{"fence":"other","stopped":true}"#,
        ] {
            assert_eq!(
                OwnerStopReply::decode(raw, "session", "original"),
                OwnerStopReply::Unknown,
                "{raw}",
            );
        }
    }

    #[test]
    fn a_settlement_requires_affirmative_confirmation_of_its_fence() {
        assert_eq!(
            owner_stop_settlement(r#"{"signalled":false}"#, "session", "original"),
            Some(false),
        );
        assert_eq!(
            owner_stop_settlement(
                r#"{"action":"settle-stop","success":true,"fence":"original","signalled":true}"#,
                "session",
                "original",
            ),
            Some(true),
        );
        for raw in [
            r#"{"success":false,"signalled":true}"#,
            r#"{"action":"stop-agent","signalled":false}"#,
            r#"{"sessionId":"other","signalled":false}"#,
            r#"{"fence":"other","signalled":false}"#,
        ] {
            assert_eq!(owner_stop_settlement(raw, "session", "original"), None);
        }
    }
}
