//! Request contracts shared by runtime configuration and employee restart.
use crate::js_json::{Object, Value, parse};
use std::ops::RangeInclusive;

pub mod change;
pub mod legacy_options;

type Decode<T> = Result<T, &'static str>;
type Text = Vec<u16>;

#[derive(Debug, PartialEq, Eq)]
pub struct Recovery {
    pub force_restart: Option<bool>,
    pub confirm_session_id: Option<Text>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    Subscription(Text),
    Local(Text),
}

#[derive(Debug, PartialEq, Eq)]
pub struct RuntimeRequest {
    pub recovery: Recovery,
    pub mode: Text,
    pub source: Source,
    pub model: Option<Text>,
    pub effort: Option<Text>,
}

/// The explicit breaker reset is optional. Other interactive request fields
/// have historically been ignored.
pub fn decode_interactive_start(body: &str) -> Option<bool> {
    let Value::Object(object) = parse(body, 128).ok()? else {
        return None;
    };
    match object.get("clearBreaker") {
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => None,
        None => Some(false),
    }
}

impl Recovery {
    pub fn decode(body: &str) -> Decode<Self> {
        let mut input = request_object(body)?;
        let result = Self::read(&mut input)?;
        no_extra_fields(&input)?;
        Ok(result)
    }

    fn read(input: &mut Object) -> Decode<Self> {
        let force_restart = match input.remove_named("forceRestart") {
            Some(Value::Bool(value)) => Some(value),
            Some(_) => return Err("forceRestart must be a boolean"),
            None => None,
        };
        let confirm_session_id = optional_text(input.remove_named("confirmSessionId"), 1..=100)
            .map_err(|()| "confirmSessionId must be a nonempty string of at most 100 characters")?;
        Ok(Self {
            force_restart,
            confirm_session_id,
        })
    }
}

impl RuntimeRequest {
    pub fn decode(body: &str) -> Decode<Self> {
        let mut input = request_object(body)?;
        let recovery = Recovery::read(&mut input)?;
        let mode = text(input.remove_named("mode"), 1..=100)
            .ok_or("mode must be a nonempty string of at most 100 characters")?;
        let source = Source::decode(input.remove_named("source"))?;
        let model =
            optional_text(input.remove_named("model"), 1..=100).map_err(|()| "Invalid model id")?;
        if model.as_ref().is_some_and(|model| !valid_model(model)) {
            return Err("Invalid model id");
        }
        let effort = optional_text(input.remove_named("effort"), 0..=30)
            .map_err(|()| "effort must be a string of at most 30 characters")?;
        no_extra_fields(&input)?;
        Ok(Self {
            recovery,
            mode,
            source,
            model,
            effort,
        })
    }
}

impl Source {
    fn decode(value: Option<Value>) -> Decode<Self> {
        let Some(Value::Object(mut source)) = value else {
            return Err("Choose a subscription or local runtime source");
        };
        let result = match text(source.remove_named("kind"), 1..=12).as_deref() {
            Some(kind) if kind.iter().copied().eq("subscription".encode_utf16()) => {
                text(source.remove_named("profileId"), 1..=100)
                    .map(Self::Subscription)
                    .ok_or("Choose a subscription profile")
            }
            Some(kind) if kind.iter().copied().eq("local".encode_utf16()) => {
                text(source.remove_named("endpointId"), 1..=100)
                    .map(Self::Local)
                    .ok_or("Choose a local model endpoint")
            }
            _ => Err("Choose a subscription or local runtime source"),
        }?;
        no_extra_fields(&source)?;
        Ok(result)
    }
}

fn request_object(body: &str) -> Decode<Object> {
    match parse(body, 3) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err("Invalid request body"),
    }
}

fn no_extra_fields(input: &Object) -> Decode<()> {
    input
        .is_empty()
        .then_some(())
        .ok_or("Unrecognized field in runtime request")
}

fn text(value: Option<Value>, limits: RangeInclusive<usize>) -> Option<Text> {
    let Some(Value::String(value)) = value else {
        return None;
    };
    limits.contains(&value.len()).then_some(value)
}

fn optional_text(value: Option<Value>, limits: RangeInclusive<usize>) -> Result<Option<Text>, ()> {
    value
        .map(|value| text(Some(value), limits).ok_or(()))
        .transpose()
}

fn valid_model(value: &[u16]) -> bool {
    let mut bytes = value.iter().map(|unit| u8::try_from(*unit).ok());
    bytes
        .next()
        .flatten()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && bytes.all(|byte| {
            byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || b"._-[]/:".contains(&byte))
        })
}

#[cfg(test)]
mod tests;
