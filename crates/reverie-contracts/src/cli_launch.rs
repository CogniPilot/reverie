//! Render the declared CLI arguments. Templates supply tokens, and the renderer supplies separators.
mod claude;
mod content;
mod direct;
mod direct_environment;
mod legacy_config;
mod merge;
mod preferences;
mod protocol;
pub mod selected_claude;
mod session_options;
mod startup;
mod token;
mod worker_fresh;

use crate::js_json::{self, Object, Value};
use reverie_core::ids::NativeOperationId;
use std::{borrow::Cow, collections::HashSet};

pub use claude::{TranscriptPlan, render_transcript_plan};
pub use content::{ConfigContent, InvalidConfigContent};
pub use direct::render_direct_claude;
pub use direct_environment::{DirectEnvironment, render_direct_environment};
pub use legacy_config::{config_environment, launch_model_override, legacy_parameters};
pub use merge::merge_stock;
pub use preferences::{ClaudePreferences, claude_preferences, sanitize_session_name};
pub use preferences::{valid_claude_advisor, valid_claude_effort};
pub use protocol::LaunchProtocolAdmission;
pub use session_options::project_session_launch_options;
pub use startup::{CliEnvironment, LocalMuxStartup, render_mux_pane_program, render_mux_startup};
pub use token::matches as token_matches;
pub use worker_fresh::FreshClaudeLaunch;

pub const STOCK_CLAUDE_LAUNCH: &str =
    include_str!("../../../apps/web/src/config/cli-registry/claude-launch.json");

#[derive(Debug, Clone, Copy)]
pub struct InvalidLaunch;

impl std::fmt::Display for InvalidLaunch {
    fn fmt(&self, display: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        display.write_str("Invalid CLI launch definition")
    }
}

pub fn render(
    definition: &str,
    params: &str,
    engine: &str,
    gates: HashSet<Vec<u16>>,
    resume_candidates: Vec<Vec<u16>>,
) -> Result<Vec<u16>, InvalidLaunch> {
    let launch = document(definition)?;
    let specs = launch
        .get("params")
        .and_then(as_object)
        .ok_or(InvalidLaunch)?;
    let values = document(params)?;
    let engine = document(engine)?;
    let parameters = Parameters {
        specs,
        values,
        engine,
        gates,
    };
    if field(&launch, "resumeSelection").is_some_and(|units| equals(units, "claude-transcript")) {
        return claude::render_registry(&launch, parameters, resume_candidates);
    }
    render_variants(&launch, &parameters)
}

fn render_variants(
    launch: &Object,
    parameters: &Parameters<'_>,
) -> Result<Vec<u16>, InvalidLaunch> {
    let variants = list(launch, "variants").ok_or(InvalidLaunch)?;
    let fallback = field(launch, "chain").is_some_and(|units| equals(units, "fallback"));
    let mut result = Vec::new();
    let mut chosen = false;
    for variant in variants {
        let variant = as_object(variant).ok_or(InvalidLaunch)?;
        if !parameters.condition(variant.get("when")) {
            continue;
        }
        if chosen {
            result.extend(" || ".encode_utf16());
        }
        parameters.write_arguments(list(variant, "args").ok_or(InvalidLaunch)?, &mut result)?;
        chosen = true;
        if !fallback {
            break;
        }
    }
    Ok(result)
}

/// Render only the fresh Claude variant using an operation's provider UUID.
/// Its caller keeps the Office session identity in the terminal environment.
pub fn render_fresh_claude(
    definition: &str,
    params: &str,
    engine: &str,
    gates: HashSet<Vec<u16>>,
    conversation: &str,
) -> Result<Vec<u16>, InvalidLaunch> {
    with_fresh_claude(
        definition,
        params,
        engine,
        gates,
        conversation,
        |parameters, args| {
            let mut result = Vec::new();
            parameters.write_arguments(args, &mut result)?;
            Ok(result)
        },
    )
}

/// Resolve the same stock template into separate UTF-8 arguments for direct execution.
pub fn render_fresh_claude_argv(
    definition: &str,
    params: &str,
    engine: &str,
    gates: HashSet<Vec<u16>>,
    conversation: &str,
) -> Result<Vec<String>, InvalidLaunch> {
    with_fresh_claude(
        definition,
        params,
        engine,
        gates,
        conversation,
        |parameters, args| {
            let mut result = Vec::new();
            parameters.for_each_argument(args, |argument| {
                for word in [argument.literal, argument.value.as_deref()]
                    .into_iter()
                    .flatten()
                {
                    result.push(String::from_utf16(word).map_err(|_| InvalidLaunch)?);
                }
                Ok(())
            })?;
            Ok(result)
        },
    )
}

fn with_fresh_claude<T>(
    definition: &str,
    params: &str,
    engine: &str,
    gates: HashSet<Vec<u16>>,
    conversation: &str,
    emit: impl FnOnce(&Parameters<'_>, &[Value]) -> Result<T, InvalidLaunch>,
) -> Result<T, InvalidLaunch> {
    let launch = document(definition)?;
    if !field(&launch, "resumeSelection").is_some_and(|units| equals(units, "claude-transcript")) {
        return Err(InvalidLaunch);
    }
    let conversation = NativeOperationId::parse(conversation).map_err(|_| InvalidLaunch)?;
    let mut engine = document(engine)?;
    let office = field(&engine, "sessionId").ok_or(InvalidLaunch)?;
    if office.is_empty() || equals(office, conversation.as_str()) {
        return Err(InvalidLaunch);
    }
    engine.set(
        "sessionId",
        Value::String(conversation.as_str().encode_utf16().collect()),
    );
    let mut values = document(params)?;
    values.remove_named("resumeId");
    let specs = launch
        .get("params")
        .and_then(as_object)
        .ok_or(InvalidLaunch)?;
    let id_spec = specs
        .get("sessionId")
        .and_then(as_object)
        .ok_or(InvalidLaunch)?;
    if !field(id_spec, "type").is_some_and(|kind| equals(kind, "engine"))
        || !field(id_spec, "source").is_some_and(|source| equals(source, "sessionId"))
    {
        return Err(InvalidLaunch);
    }
    let parameters = Parameters {
        specs,
        values,
        engine,
        gates,
    };
    emit(&parameters, fresh_claude_arguments(&launch)?)
}

fn fresh_claude_arguments(launch: &Object) -> Result<&[Value], InvalidLaunch> {
    let mut choices = list(launch, "variants")
        .ok_or(InvalidLaunch)?
        .iter()
        .filter_map(as_object)
        .filter(|variant| field(variant, "id").is_some_and(|id| equals(id, "new")));
    let variant = choices.next().ok_or(InvalidLaunch)?;
    if choices.next().is_some() || variant.get("when").is_some() {
        return Err(InvalidLaunch);
    }
    let args = list(variant, "args").ok_or(InvalidLaunch)?;
    let mut identities = 0;
    for value in args {
        let arg = as_object(value).ok_or(InvalidLaunch)?;
        let flag = field(arg, "flag");
        let literal = field(arg, "lit");
        if [flag, literal].into_iter().flatten().any(resume_token) {
            return Err(InvalidLaunch);
        }
        if flag.is_some_and(|name| equals(name, "--session-id")) {
            if literal.is_some()
                || arg.get("when").is_some()
                || !field(arg, "valueFrom").is_some_and(|value| equals(value, "sessionId"))
            {
                return Err(InvalidLaunch);
            }
            identities += 1;
        }
    }
    (identities == 1).then_some(args).ok_or(InvalidLaunch)
}

fn resume_token(token: &[u16]) -> bool {
    let name = token
        .split(|unit| *unit == u16::from(b'='))
        .next()
        .unwrap_or(token);
    ["--resume", "--continue", "--fork-session", "-r", "-c"]
        .iter()
        .any(|flag| equals(name, flag))
}

fn document(wire: &str) -> Result<Object, InvalidLaunch> {
    match js_json::parse(wire, 128) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err(InvalidLaunch),
    }
}

fn as_object(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

fn units(value: &Value) -> Option<&[u16]> {
    match value {
        Value::String(units) => Some(units),
        _ => None,
    }
}

fn field<'a>(object: &'a Object, name: &str) -> Option<&'a [u16]> {
    object.get(name).and_then(units)
}

fn list<'a>(object: &'a Object, name: &str) -> Option<&'a [Value]> {
    match object.get(name)? {
        Value::Array(values) => Some(values),
        _ => None,
    }
}

pub(super) fn equals(units: &[u16], ascii: &str) -> bool {
    units.iter().copied().eq(ascii.encode_utf16())
}

fn raw_text(value: &Value) -> Option<Cow<'_, [u16]>> {
    match value {
        Value::Bool(value) => Some(Cow::Owned(value.to_string().encode_utf16().collect())),
        Value::String(value) => Some(Cow::Borrowed(value)),
        _ => None,
    }
}

struct Parameters<'a> {
    specs: &'a Object,
    values: Object,
    engine: Object,
    gates: HashSet<Vec<u16>>,
}

impl Parameters<'_> {
    fn resolve(&self, name: &[u16]) -> Option<Cow<'_, [u16]>> {
        let spec = self.specs.get_units(name).and_then(as_object)?;
        let kind = field(spec, "type")?;
        if equals(kind, "engine") {
            return self
                .engine
                .get_units(field(spec, "source")?)
                .and_then(raw_text);
        }
        let raw = self.values.get_units(name);
        if equals(kind, "bool") {
            return raw
                .filter(|value| matches!(value, Value::Bool(_)))
                .and_then(raw_text);
        }
        if equals(kind, "enum") {
            return enum_value(spec, raw);
        }
        if !equals(kind, "token") {
            return None;
        }
        let raw = raw.and_then(raw_text)?;
        let pattern = String::from_utf16(field(spec, "pattern")?).ok()?;
        token_matches(&pattern, &raw).then_some(raw)
    }

    fn condition(&self, value: Option<&Value>) -> bool {
        let Some(value) = value else {
            return true;
        };
        let Some(condition) = as_object(value) else {
            return false;
        };
        if let Some(children) = list(condition, "allOf") {
            return children.iter().all(|child| self.condition(Some(child)));
        }
        if let Some(children) = list(condition, "anyOf") {
            return children.iter().any(|child| self.condition(Some(child)));
        }
        if let Some(child) = condition.get("not") {
            return !self.condition(Some(child));
        }
        if let Some(gate) = field(condition, "capabilityGate") {
            return self.gates.contains(gate);
        }
        self.parameter_condition(condition)
    }

    fn parameter_condition(&self, condition: &Object) -> bool {
        let Some(name) = field(condition, "param") else {
            return false;
        };
        let raw = self.values.get_units(name);
        if let Some(state) = field(condition, "state") {
            let set = matches!(raw, Some(Value::Bool(_))) || self.resolve(name).is_some();
            return if equals(state, "set") { set } else { !set };
        }
        match condition.get("is") {
            Some(expected @ Value::Bool(_)) => raw == Some(expected),
            Some(Value::String(expected)) => {
                self.resolve(name).as_deref() == Some(expected.as_slice())
            }
            _ => false,
        }
    }

    fn write_arguments(&self, args: &[Value], out: &mut Vec<u16>) -> Result<(), InvalidLaunch> {
        let mut emitted = false;
        self.for_each_argument(args, |argument| {
            if emitted {
                out.push(b' ' as u16);
            }
            argument.write(out);
            emitted = true;
            Ok(())
        })
    }

    fn for_each_argument(
        &self,
        args: &[Value],
        mut emit: impl FnMut(Argument<'_>) -> Result<(), InvalidLaunch>,
    ) -> Result<(), InvalidLaunch> {
        for arg in args {
            let arg = as_object(arg).ok_or(InvalidLaunch)?;
            if !self.condition(arg.get("when")) {
                continue;
            }
            let Some(argument) = argument(arg, self)? else {
                continue;
            };
            emit(argument)?;
        }
        Ok(())
    }
}

fn enum_value<'a>(spec: &'a Object, raw: Option<&'a Value>) -> Option<Cow<'a, [u16]>> {
    let candidate = raw.and_then(raw_text).filter(|candidate| {
        list(spec, "values").is_some_and(|values| {
            values
                .iter()
                .any(|value| units(value) == Some(candidate.as_ref()))
        })
    });
    candidate.or_else(|| field(spec, "default").map(Cow::Borrowed))
}

struct Argument<'a> {
    literal: Option<&'a [u16]>,
    value: Option<Cow<'a, [u16]>>,
    quote: &'a [u16],
}

impl Argument<'_> {
    fn write(&self, out: &mut Vec<u16>) {
        if let Some(literal) = self.literal {
            out.extend_from_slice(literal);
        }
        if let Some(value) = &self.value {
            if self.literal.is_some() {
                out.push(b' ' as u16);
            }
            token::write_token(value, self.quote, out);
        }
    }
}

fn argument<'a>(
    spec: &'a Object,
    params: &'a Parameters<'_>,
) -> Result<Option<Argument<'a>>, InvalidLaunch> {
    let literal = field(spec, "lit");
    let flag = field(spec, "flag");
    let fixed = field(spec, "value");
    if [literal, flag, fixed]
        .into_iter()
        .flatten()
        .any(|word| !token::bare(word))
    {
        return Err(InvalidLaunch);
    }
    let value = if literal.is_some() {
        None
    } else if let Some(param) = field(spec, "valueFrom") {
        let Some(value) = params.resolve(param) else {
            return Ok(None);
        };
        Some(value)
    } else {
        fixed.map(Cow::Borrowed)
    };
    let literal = literal.or(flag);
    if literal.is_none() && value.is_none() {
        return Err(InvalidLaunch);
    }
    Ok(Some(Argument {
        literal,
        value,
        quote: field(spec, "quote").unwrap_or_default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_defaults_gates_and_literal_text_without_losing_utf16() {
        let definition = r#"{
            "chain":"fallback",
            "params":{
                "profile":{"type":"enum","values":["first"],"default":"first"},
                "name":{"type":"engine","source":"sessionName"}
            },
            "variants":[
                {"id":"new","args":[{"lit":"provider"},
                    {"flag":"--profile","valueFrom":"profile"},
                    {"flag":"--name","valueFrom":"name","quote":"double",
                      "when":{"allOf":[{"capabilityGate":"name"},{"param":"name","state":"set"}]}}]},
                {"id":"legacy","args":[{"lit":"provider-legacy"}]}
            ]
        }"#;
        let gate = HashSet::from(["name".encode_utf16().collect()]);
        let rendered = render(
            definition,
            "{}",
            r#"{"sessionName":"a\ud800b"}"#,
            gate,
            Vec::new(),
        )
        .unwrap();
        let expected = r#""provider --profile first --name \"a\ud800b\" || provider-legacy""#;
        assert_eq!(
            Value::String(rendered),
            js_json::parse(expected, 1).unwrap()
        );
    }

    #[test]
    fn a_template_literal_cannot_contain_a_command_separator() {
        let definition = r#"{"params":{},"variants":[{"args":[{"lit":"provider;"}]}]}"#;
        assert!(render(definition, "{}", "{}", HashSet::new(), Vec::new()).is_err());
    }

    #[test]
    fn fresh_claude_passes_only_the_operation_conversation_to_the_new_variant() {
        let launch = r#"{
            "resumeSelection":"claude-transcript",
            "params":{"sessionId":{"type":"engine","source":"sessionId"}},
            "variants":[
              {"id":"resume","args":[{"lit":"claude"},{"flag":"--resume","value":"archived"}]},
              {"id":"new","args":[{"lit":"claude"},{"flag":"--session-id","valueFrom":"sessionId"}]}
            ]
        }"#;
        let params = r#"{"resumeId":"archived"}"#;
        let office = "20000000-0000-4000-8000-000000000002";
        let engine = format!(r#"{{"sessionId":"{office}"}}"#);
        let new_id = "30000000-0000-4000-8000-000000000003";
        let rendered =
            render_fresh_claude(launch, params, &engine, HashSet::new(), new_id).unwrap();
        assert_eq!(
            String::from_utf16(&rendered).unwrap(),
            format!("claude --session-id {new_id}")
        );
        assert_eq!(
            render_fresh_claude_argv(launch, params, &engine, HashSet::new(), new_id).unwrap(),
            ["claude", "--session-id", new_id]
        );
        assert!(render_fresh_claude(launch, params, &engine, HashSet::new(), office).is_err());
        let wrong = launch.replace(r#""flag":"--session-id""#, r#""flag":"--resume""#);
        assert!(render_fresh_claude(&wrong, params, &engine, HashSet::new(), new_id).is_err());
    }
}
