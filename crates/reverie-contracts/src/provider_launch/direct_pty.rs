//! Render the exact direct-terminal execution bound to a provider launch.

use super::{LaunchScope, string};
use crate::{
    js_json::{self, Object, Value},
    worker_launch::office_command::{self, BrokerSettings, RecordedLaunch, Refusal},
};

pub struct EnvironmentOverride {
    pub key: Vec<u16>,
    pub value: Option<Vec<u16>>,
}

pub struct DirectPtyRecipe<'a> {
    pub binary: Vec<u16>,
    pub args: Vec<Vec<u16>>,
    pub environment: &'a str,
    pub overrides: Vec<EnvironmentOverride>,
}

#[derive(Debug)]
pub enum DirectPtyRecipeError {
    Environment,
    Worker(Refusal),
}

impl LaunchScope {
    pub fn direct_pty_execution(
        &self,
        recipe: DirectPtyRecipe<'_>,
        settings: BrokerSettings<'_>,
        recorded: Option<&RecordedLaunch>,
        stringify_undefined: bool,
    ) -> Result<String, DirectPtyRecipeError> {
        let planned = office_command::pty_command(
            settings,
            &self.session,
            &self.directory,
            recipe.binary,
            recipe.args,
            recorded,
        )
        .map_err(DirectPtyRecipeError::Worker)?;
        let env = merged_environment(
            recipe.environment,
            recipe.overrides,
            planned.broker_socket,
            stringify_undefined,
        )?;
        let arguments = Value::Array(planned.args.into_iter().map(Value::String).collect());
        let mut command = String::new();
        js_json::stringify(
            &Value::Array(vec![Value::String(planned.binary), arguments]),
            &mut command,
        );
        let mut execution = Object::default();
        execution.set("kind", string("pty"));
        execution.set("sessionId", Value::String(self.session.clone()));
        execution.set("owner", self.owner.clone());
        execution.set("mode", Value::String(self.mode.clone()));
        execution.set("command", string(&command));
        execution.set("cwd", Value::String(self.directory.clone()));
        execution.set("environment", Value::Object(env));
        let mut encoded = String::new();
        js_json::stringify(&Value::Object(execution), &mut encoded);
        Ok(encoded)
    }
}

fn merged_environment(
    inherited: &str,
    overrides: Vec<EnvironmentOverride>,
    broker_socket: Option<Vec<u16>>,
    stringify_undefined: bool,
) -> Result<Object, DirectPtyRecipeError> {
    let Ok(Value::Object(mut env)) = js_json::parse(inherited, 2) else {
        return Err(DirectPtyRecipeError::Environment);
    };
    if env
        .entries()
        .iter()
        .any(|(_, value)| !matches!(value, Value::String(_)))
    {
        return Err(DirectPtyRecipeError::Environment);
    }
    for entry in overrides {
        let value = match entry.value {
            Some(value) => Value::String(value),
            None if stringify_undefined => string("undefined"),
            None => Value::Null,
        };
        env.insert(entry.key, value);
    }
    if let Some(socket) = broker_socket {
        env.set("REVERIE_WORKER_SOCKET", Value::String(socket));
    }
    let mut merged = Object::default();
    for (key, value) in env.into_entries() {
        // Match JSON.stringify omitting an undefined property on the compatibility PTY path.
        if value != Value::Null {
            merged.insert(key, value);
        }
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn direct_recipe_preserves_the_original_wire_and_platform_environment_semantics() {
        let scope = LaunchScope::from_json(
            r#"{"sessionId":"session","owner":"person","mode":"shell","workingDir":"/synthetic","transport":"local-pty"}"#,
        )
        .unwrap();
        for stringify_undefined in [true, false] {
            let recipe = DirectPtyRecipe {
                binary: units("fixture"),
                args: vec![vec![0xd800], units("literal")],
                environment: r#"{"PATH":"/bin","OVERRIDE":"existing","__proto__":"ordinary"}"#,
                overrides: vec![
                    EnvironmentOverride {
                        key: units("OVERRIDE"),
                        value: Some(units("selected")),
                    },
                    EnvironmentOverride {
                        key: units("UNDEFINED"),
                        value: None,
                    },
                ],
            };
            let wire = scope
                .direct_pty_execution(
                    recipe,
                    BrokerSettings {
                        broker: None,
                        viewer: None,
                    },
                    None,
                    stringify_undefined,
                )
                .unwrap();
            assert!(scope.matches_execution(&wire));
            let platform_entry = if stringify_undefined {
                r#","UNDEFINED":"undefined""#
            } else {
                ""
            };
            let expected = format!(
                r#"{{"kind":"pty","sessionId":"session","owner":"person","mode":"shell","command":"[\"fixture\",[\"\\ud800\",\"literal\"]]","cwd":"/synthetic","environment":{{"PATH":"/bin","OVERRIDE":"selected","__proto__":"ordinary"{platform_entry}}}}}"#
            );
            assert_eq!(wire, expected);
        }
    }

    #[test]
    fn recorded_worker_endpoint_overrides_the_inherited_and_hook_environment() {
        let scope = LaunchScope::from_json(
            r#"{"sessionId":"session","owner":null,"mode":"claude","workingDir":"/synthetic","transport":"native-ordinary","brokerSocket":"/synthetic/original.sock"}"#,
        )
        .unwrap();
        let launch = RecordedLaunch::new(
            "11111111-1111-4111-8111-111111111111",
            "/synthetic/original.sock",
        )
        .unwrap();
        let recipe = DirectPtyRecipe {
            binary: units("fixture"),
            args: vec![units("literal")],
            environment: r#"{"REVERIE_WORKER_SOCKET":"/synthetic/inherited.sock"}"#,
            overrides: vec![EnvironmentOverride {
                key: units("REVERIE_WORKER_SOCKET"),
                value: Some(units("/synthetic/hook.sock")),
            }],
        };
        let changed = units("/synthetic/changed.sock");
        let wire = scope
            .direct_pty_execution(
                recipe,
                BrokerSettings {
                    broker: Some(&changed),
                    viewer: None,
                },
                Some(&launch),
                true,
            )
            .unwrap();
        assert!(wire.contains(r#""REVERIE_WORKER_SOCKET":"/synthetic/original.sock""#));
        assert!(wire.contains("reverie-worker-exec"));
        assert!(wire.contains("--attempt-id"));
        assert!(scope.matches_execution(&wire));
    }
}
