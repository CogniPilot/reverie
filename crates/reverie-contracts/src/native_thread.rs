//! Persisted provider thread codecs. Selecting a codec grants no runtime authority.
use crate::js_json::{self, Object, ParseError, Value, truthy};
use reverie_core::chat_message::trim;
use serde::{Deserialize, Serialize, de::value::StrDeserializer};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum Profile {
    #[serde(rename = "conversation-chain-v1")]
    ConversationChain,
    #[serde(rename = "nested-resume-v1")]
    NestedResume,
    #[serde(rename = "forkable-continue-v1")]
    ForkableContinue,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Reboot {
    NativeRequired,
    NativeOrNew,
    PersistentRecord,
}

#[derive(Deserialize)]
pub struct RebootProtocol {
    pub(crate) profile: Option<Profile>,
    pub(crate) reboot: Option<Reboot>,
}

static EMPTY_TARGET: Value = Value::String(Vec::new());

const RESUME: &str = "resumeSessionId";
const CODEX: &str = "codexConfig";
const OPENCODE: &str = "openCodeConfig";
const CONTINUE: &str = "continueSession";

pub(crate) fn object(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

pub(crate) fn parse_object(wire: &str) -> Result<Object, ParseError> {
    match js_json::parse(wire, 128)? {
        Value::Object(object) => Ok(object),
        _ => Err(ParseError::Syntax),
    }
}

impl Profile {
    pub fn from_name(name: &str) -> Option<Self> {
        Self::deserialize(StrDeserializer::<serde::de::value::Error>::new(name)).ok()
    }

    pub(crate) fn binding(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::ConversationChain => None,
            Self::NestedResume => Some((CODEX, RESUME)),
            Self::ForkableContinue => Some((OPENCODE, CONTINUE)),
        }
    }

    pub fn read_json(self, state: &str) -> Result<Option<String>, ParseError> {
        let state = parse_object(state)?;
        Ok(self.read_from(&state).map(encoded))
    }

    pub fn launch_json(self, state: &str, target: &str) -> Result<String, ParseError> {
        let state = parse_object(state)?;
        let target = js_json::parse(target, 1)?;
        Ok(encoded(&Value::Object(
            self.launch_config(&state, Some(&target)),
        )))
    }

    pub(crate) fn read_from(self, state: &Object) -> Option<&Value> {
        match self {
            Self::ConversationChain => conversation(state),
            Self::NestedResume => nested(state),
            Self::ForkableContinue => forkable(state),
        }
    }

    fn launch_config(self, state: &Object, target: Option<&Value>) -> Object {
        let mut config = Object::default();
        let resume = (self == Self::ConversationChain)
            .then_some(target)
            .flatten();
        if let Some(value) = resume {
            config.set(RESUME, value.clone());
        }
        if self == Self::NestedResume {
            let mut provider = Object::spread(state.get(CODEX));
            replace(&mut provider, RESUME, nested(state));
            config.set(CODEX, Value::Object(provider));
        } else if let Some(value) = state.get(CODEX) {
            config.set(CODEX, value.clone());
        }
        config
    }
}

fn encoded(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}

fn conversation(state: &Object) -> Option<&Value> {
    let tail = match state.get("claudeSessionChain") {
        Some(Value::Array(chain)) => chain.last(),
        _ => None,
    };
    tail.filter(|value| truthy(value))
        .or_else(|| state.get(RESUME).filter(|value| truthy(value)))
        .or_else(|| state.get("id"))
}

fn nested(state: &Object) -> Option<&Value> {
    let value = state
        .get(CODEX)
        .and_then(object)
        .and_then(|config| config.get(RESUME))
        .filter(|value| truthy(value))
        .or_else(|| state.get(RESUME))?;
    matches!(value, Value::String(text) if !trim(text).is_empty()).then_some(value)
}

fn forkable(state: &Object) -> Option<&Value> {
    let config = object(state.get(OPENCODE)?)?;
    if config.get("forkSession") == Some(&Value::Bool(true)) {
        return None;
    }
    let value = config.get(CONTINUE)?;
    matches!(value, Value::String(text) if !text.is_empty()).then_some(value)
}

fn replace(object: &mut Object, name: &str, value: Option<&Value>) {
    match value {
        Some(value) => object.set(name, value.clone()),
        None => {
            object.remove_named(name);
        }
    }
}

/// Attach a thread observed in a provider rollout to its original saved row.
pub fn set_nested_resume(state: &mut Object, thread: &[u16]) {
    let mut config = Object::spread(state.get(CODEX));
    config.set(RESUME, Value::String(thread.to_vec()));
    state.set(CODEX, Value::Object(config));
}

impl RebootProtocol {
    pub fn selection_json(&self, state: &str) -> Result<Option<String>, ParseError> {
        let state = parse_object(state)?;
        let Some((profile, target)) = self.select(&state) else {
            return Ok(None);
        };
        let profile = serde_json::to_string(&profile).map_err(|_| ParseError::Syntax)?;
        Ok(Some(format!(
            r#"{{"profile":{profile},"target":{}}}"#,
            encoded(target)
        )))
    }

    pub(crate) fn apply(&self, state: &mut Object) {
        let Some((profile, target)) = self.select(state) else {
            return;
        };
        let config = profile.launch_config(state, Some(target));
        for name in [RESUME, CODEX] {
            replace(state, name, config.get(name));
        }
    }

    pub(crate) fn select<'a>(&self, state: &'a Object) -> Option<(Profile, &'a Value)> {
        let reboot = self.reboot?;
        let profile = match reboot {
            Reboot::PersistentRecord => Profile::ConversationChain,
            _ => self.profile?,
        };
        let target = profile
            .read_from(state)
            .or_else(|| matches!(reboot, Reboot::NativeOrNew).then_some(&EMPTY_TARGET))?;
        Some((profile, target))
    }
}
