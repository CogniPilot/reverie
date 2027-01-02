//! Rebind the legacy provider options to the selected account and conversation.
use crate::js_json::{Object, ParseError, Value, parse, stringify, truthy};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThreadKey {
    ContinueSession,
    ResumeSessionId,
}

impl ThreadKey {
    fn key(&self) -> &'static str {
        match self {
            Self::ContinueSession => "continueSession",
            Self::ResumeSessionId => "resumeSessionId",
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Departure {
    Configured(Vec<u16>),
    ObservedAlias,
    LegacyValueWithoutThread,
}

pub fn departure(previous: Option<&str>, resume: Option<&[u16]>) -> Result<Departure, ParseError> {
    if let Some(Value::Object(options)) = previous.map(|json| parse(json, 128)).transpose()? {
        for key in [ThreadKey::ContinueSession, ThreadKey::ResumeSessionId] {
            if let Some(value) = options.get(key.key()).filter(|value| truthy(value)) {
                return Ok(match value {
                    Value::String(thread) => Departure::Configured(thread.clone()),
                    _ => Departure::LegacyValueWithoutThread,
                });
            }
        }
    }
    Ok(resume
        .filter(|thread| !thread.is_empty())
        .map_or(Departure::ObservedAlias, |thread| {
            Departure::Configured(thread.to_vec())
        }))
}

pub struct Rebind {
    pub model: Option<Vec<u16>>,
    pub effort: Option<Vec<u16>>,
    pub effort_field: Option<Vec<u16>>,
    pub thread: Option<Vec<u16>>,
    pub thread_key: ThreadKey,
}

pub fn rebind(previous: Option<&str>, next: Rebind) -> Result<String, ParseError> {
    let previous = previous.map(|json| parse(json, 128)).transpose()?;
    let mut options = Object::spread(previous.as_ref());
    for key in [
        "continueSession",
        "resumeSessionId",
        "forkSession",
        "configContent",
    ] {
        options.remove_named(key);
    }
    replace_text(&mut options, "model".encode_utf16().collect(), next.model);
    if let Some(field) = next.effort_field.filter(|field| !field.is_empty()) {
        replace_text(&mut options, field, next.effort);
    }
    if let Some(thread) = next.thread.filter(|thread| !thread.is_empty()) {
        options.set(next.thread_key.key(), Value::String(thread));
    }
    let mut wire = String::new();
    stringify(&Value::Object(options), &mut wire);
    Ok(wire)
}

fn replace_text(options: &mut Object, field: Vec<u16>, value: Option<Vec<u16>>) {
    if let Some(value) = value {
        options.insert(field, Value::String(value));
    } else {
        options.remove(&field);
    }
}

#[cfg(test)]
mod tests {
    use super::{Departure, Rebind, ThreadKey, departure, rebind};

    #[test]
    fn rebind_retires_prior_launch_selectors_and_keeps_the_permission_and_display_options() {
        let wire = rebind(
            Some(
                r#"{"model":"old","resumeSessionId":"old","forkSession":true,"configContent":"old","reasoningEffort":"high","animations":false,"dangerouslyBypassApprovals":false}"#,
            ),
            Rebind {
                model: None,
                effort: None,
                effort_field: Some("reasoningEffort".encode_utf16().collect()),
                thread: Some("new".encode_utf16().collect()),
                thread_key: ThreadKey::ContinueSession,
            },
        )
        .unwrap();
        assert_eq!(
            wire,
            r#"{"animations":false,"dangerouslyBypassApprovals":false,"continueSession":"new"}"#
        );
    }

    #[test]
    fn rebind_preserves_custom_legacy_keys_and_values_as_utf16() {
        let wire = rebind(
            None,
            Rebind {
                model: Some(vec![0xd800]),
                effort: Some("high".encode_utf16().collect()),
                effort_field: Some(vec![0xdc00]),
                thread: None,
                thread_key: ThreadKey::ResumeSessionId,
            },
        )
        .unwrap();
        assert_eq!(wire, r#"{"model":"\ud800","\udc00":"high"}"#);
    }

    #[test]
    fn departing_thread_preserves_precedence_and_suppresses_an_alias_for_a_truthy_legacy_value() {
        let fallback: Vec<_> = "fallback".encode_utf16().collect();
        assert_eq!(
            departure(
                Some(r#"{"continueSession":"\ud800","resumeSessionId":"later"}"#),
                Some(&fallback),
            ),
            Ok(Departure::Configured(vec![0xd800])),
        );
        assert_eq!(
            departure(
                Some(r#"{"continueSession":"","resumeSessionId":"resume"}"#),
                Some(&fallback),
            ),
            Ok(Departure::Configured("resume".encode_utf16().collect())),
        );
        assert_eq!(
            departure(Some(r#"{"continueSession":17}"#), Some(&fallback)),
            Ok(Departure::LegacyValueWithoutThread),
        );
        assert_eq!(
            departure(Some(r#"{"continueSession":false}"#), Some(&fallback)),
            Ok(Departure::Configured(fallback)),
        );
        assert_eq!(departure(None, Some(&[])), Ok(Departure::ObservedAlias));
    }
}
