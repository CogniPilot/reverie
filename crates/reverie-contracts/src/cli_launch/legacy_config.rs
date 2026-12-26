//! Project saved CLI settings through the currently selected launch declaration.
use super::{InvalidLaunch, as_object, document, equals, field, token_matches, units};
use crate::js_json::{self, Object, Value};

struct LegacyConfig {
    specs: Object,
    aliases: Object,
    values: Object,
}

impl LegacyConfig {
    fn parse(definition: &str, raw: &str) -> Result<Self, InvalidLaunch> {
        let mut definition = document(definition)?;
        let Some(Value::Object(specs)) = definition.remove_named("params") else {
            return Err(InvalidLaunch);
        };
        let aliases = Object::spread(definition.get("legacyConfigAliases"));
        Ok(Self {
            specs,
            aliases,
            values: document(raw)?,
        })
    }

    fn value(&self, parameter: &[u16]) -> Option<&Value> {
        let key = self
            .aliases
            .get_units(parameter)
            .and_then(units)
            .unwrap_or(parameter);
        self.values.get_units(key)
    }

    fn parameters(&self) -> Object {
        let mut params = Object::default();
        for (name, spec) in self.specs.entries() {
            if as_object(spec)
                .and_then(|spec| field(spec, "type"))
                .is_some_and(|kind| equals(kind, "engine"))
            {
                continue;
            }
            if let Some(value @ (Value::Bool(_) | Value::String(_))) = self.value(name) {
                params.insert(name.clone(), value.clone());
            }
        }
        params
    }

    fn environment(&self, mappings: &[Value]) -> Object {
        let mut environment = Object::default();
        for mapping in mappings.iter().filter_map(as_object) {
            if let Some((name, value)) = self.mapped_value(mapping) {
                environment.insert(name.to_vec(), value.clone());
            }
        }
        environment
    }

    fn mapped_value<'a>(&'a self, mapping: &'a Object) -> Option<(&'a [u16], &'a Value)> {
        let name = field(mapping, "name")?;
        let from = field(mapping, "fromParam")?;
        let spec = self.specs.get_units(from).and_then(as_object)?;
        let value = self.value(from)?;
        valid_export(spec, units(value)?).then_some((name, value))
    }
}

fn valid_export(spec: &Object, value: &[u16]) -> bool {
    let Some(kind) = field(spec, "type") else {
        return false;
    };
    if equals(kind, "enum") {
        return super::list(spec, "values")
            .is_some_and(|values| values.iter().any(|item| units(item) == Some(value)));
    }
    if equals(kind, "token") {
        return field(spec, "pattern")
            .and_then(|pattern| String::from_utf16(pattern).ok())
            .is_some_and(|pattern| token_matches(&pattern, value));
    }
    true
}

pub fn legacy_parameters(definition: &str, raw: &str) -> Result<String, InvalidLaunch> {
    Ok(to_json(LegacyConfig::parse(definition, raw)?.parameters()))
}

pub fn config_environment(
    definition: &str,
    raw: &str,
    mappings: &str,
) -> Result<String, InvalidLaunch> {
    let Value::Array(mappings) = js_json::parse(mappings, 128).map_err(|_| InvalidLaunch)? else {
        return Err(InvalidLaunch);
    };
    Ok(to_json(
        LegacyConfig::parse(definition, raw)?.environment(&mappings),
    ))
}

/// Change the model for one launch without changing the saved provider options.
pub(super) fn set_launch_model(options: &mut Object, field: Option<&[u16]>, model: &[u16]) {
    let model = Value::String(model.to_vec());
    if let Some(field) = field.filter(|field| !field.is_empty()) {
        let mut provider = Object::spread(options.get_units(field));
        provider.set("model", model);
        options.insert(field.to_vec(), Value::Object(provider));
    } else {
        options.set("model", model);
    }
}

pub fn launch_model_override(
    field: Option<&[u16]>,
    saved: Option<&str>,
    model: &[u16],
) -> Result<String, InvalidLaunch> {
    let mut options = Object::default();
    if let (Some(field), Some(saved)) = (field.filter(|field| !field.is_empty()), saved) {
        let value = js_json::parse(saved, 128).map_err(|_| InvalidLaunch)?;
        options.insert(field.to_vec(), value);
    }
    set_launch_model(&mut options, field, model);
    Ok(to_json(options))
}

fn to_json(object: Object) -> String {
    let mut output = String::new();
    js_json::stringify(&Value::Object(object), &mut output);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_override_uses_the_declared_location_and_preserves_saved_parameters() {
        let field = "piConfig".encode_utf16().collect::<Vec<_>>();
        let model = "custom/q".encode_utf16().collect::<Vec<_>>();
        let saved = r#"{"model":"saved","thinking":"low","resumeSessionId":"\ud800"}"#;

        assert_eq!(
            launch_model_override(Some(&field), Some(saved), &model).unwrap(),
            r#"{"piConfig":{"model":"custom/q","thinking":"low","resumeSessionId":"\ud800"}}"#
        );
        assert_eq!(
            launch_model_override(None, None, &model).unwrap(),
            r#"{"model":"custom/q"}"#
        );
    }

    #[test]
    fn applies_declared_aliases_and_validates_exported_values() {
        let definition = r#"{"params":{"mode":{"type":"enum","values":["ask"]},"model":{"type":"token","pattern":"model"},"engine":{"type":"engine"}},"legacyConfigAliases":{"mode":"permissionMode"}}"#;
        let mappings =
            r#"[{"name":"MODE","fromParam":"mode"},{"name":"MODEL","fromParam":"model"}]"#;
        let raw = r#"{"permissionMode":"ask","model":"a/b","mode":"ignored","engine":"ignored"}"#;
        assert_eq!(
            legacy_parameters(definition, raw).unwrap(),
            r#"{"mode":"ask","model":"a/b"}"#
        );
        assert_eq!(
            config_environment(definition, raw, mappings).unwrap(),
            r#"{"MODE":"ask","MODEL":"a/b"}"#
        );
        let raw = r#"{"permissionMode":"escalated","model":"needs space"}"#;
        assert_eq!(config_environment(definition, raw, mappings).unwrap(), "{}");
    }
}
