//! Canonical fingerprints for boxed launch approval and existing-provider correlation.
use crate::{
    boxed_provider::HookMode,
    docker_worker_selection::digest_value,
    js_json::{self, Object, ParseError, Value, truthy},
    native_thread::{Profile, Reboot, RebootProtocol, object, parse_object},
};
use serde::Deserialize;

pub const RECIPE_FIELDS: &[&str] = &[
    "mode",
    "workingDir",
    "model",
    "effort",
    "advisorModel",
    "claudeMode",
    "allowedTools",
    "subscriptionProfile",
    "customModel",
    "runtimeThreads",
    "openCodeConfig",
    "codexConfig",
    "geminiConfig",
    "antigravityConfig",
    "piConfig",
    "grokConfig",
    "deepSeekConfig",
    "ompConfig",
    "resumeSessionId",
    "claudeSessionChain",
    "__envOverrides",
    "__customModel",
];

/// Observations from the caller's locked stock registry. A missing profile
/// keeps all persisted facts in the existing-provider comparison.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Protocol {
    #[serde(flatten)]
    thread: RebootProtocol,
    claude_mode: Option<String>,
}

/// The shipped modes supported by the standalone provider observer. Callers
/// must first establish that the installation uses the shipped definition.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum StockProvider {
    Claude,
    Codex,
    OpenCode,
}

impl StockProvider {
    pub fn from_mode(mode: &str) -> Option<Self> {
        match mode {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "opencode" => Some(Self::OpenCode),
            _ => None,
        }
    }

    pub fn protocol(self) -> Protocol {
        let (profile, reboot, claude_mode) = match self {
            Self::Claude => (
                Profile::ConversationChain,
                Reboot::NativeRequired,
                Some("dangerously-skip-permissions"),
            ),
            Self::Codex => (Profile::NestedResume, Reboot::NativeOrNew, None),
            Self::OpenCode => (Profile::ForkableContinue, Reboot::NativeRequired, None),
        };
        Protocol {
            thread: RebootProtocol {
                profile: Some(profile),
                reboot: Some(reboot),
            },
            claude_mode: claude_mode.map(str::to_owned),
        }
    }

    pub fn hooks(self) -> HookMode {
        match self {
            Self::Claude => HookMode::Generation,
            Self::Codex | Self::OpenCode => HookMode::None,
        }
    }
}

pub struct Source {
    employee: Object,
    saved: Object,
    protocol: Protocol,
}

impl Source {
    pub fn parse(employee: &str, saved: &str, protocol: Protocol) -> Result<Self, ParseError> {
        let inputs = parse_object(employee)?;
        let mut employee = Object::default();
        for key in [
            "employeeId",
            "owner",
            "sessionId",
            "generation",
            "recipe",
            "thread",
        ] {
            employee.set(key, inputs.get(key).cloned().unwrap_or(Value::Null));
        }
        Ok(Self {
            employee,
            saved: parse_object(saved)?,
            protocol,
        })
    }

    pub(crate) fn from_company(
        employee: &str,
        saved: &str,
        protocol: Protocol,
    ) -> Result<Self, ParseError> {
        let persisted = parse_object(employee)?;
        let mut employee = Object::default();
        for (wire, field) in [
            ("employeeId", "id"),
            ("owner", "owner"),
            ("sessionId", "sessionId"),
            ("generation", "sessionGeneration"),
            ("recipe", "runtimeRecipe"),
            ("thread", "threadId"),
        ] {
            employee.set(wire, persisted.get(field).cloned().unwrap_or(Value::Null));
        }
        Ok(Self {
            employee,
            saved: parse_object(saved)?,
            protocol,
        })
    }

    /// Check the original session and its holds before relying on the saved recipe.
    pub(crate) fn current_session(
        &self,
        session: &str,
        owner: Option<&[u16]>,
        container: Option<&str>,
    ) -> bool {
        let matches = |value: Option<&Value>, expected: &str| match value {
            Some(Value::String(text)) => text.iter().copied().eq(expected.encode_utf16()),
            _ => false,
        };
        let owner_matches = match (self.saved.get("owner"), owner) {
            (None, None) => true,
            (Some(Value::String(text)), Some(owner)) => text.as_slice() == owner,
            _ => false,
        };
        matches(self.saved.get("id"), session)
            && owner_matches
            && !["remote", "providerDispatchHeld", "terminalInputHeld"]
                .iter()
                .any(|field| self.saved.get(field).is_some_and(truthy))
            && self
                .saved
                .get("docker")
                .filter(|value| truthy(value))
                .is_none_or(|value| {
                    container.is_some_and(|container| {
                        object(value)
                            .is_some_and(|docker| matches(docker.get("containerName"), container))
                    })
                })
    }

    pub fn launch_digest(&self) -> String {
        self.launch_of(&self.saved)
    }

    pub fn provider_digest(&self) -> String {
        let Some(profile) = self.protocol.thread.profile else {
            return self.launch_digest();
        };
        let mut value = self.employee.clone();
        let recipe = value.remove_named("recipe").unwrap_or(Value::Null);
        value.set("recipe", project_recipe(recipe, Some(profile)));
        if profile == Profile::ForkableContinue {
            value.set("thread", Value::Null);
        }
        let mut fields = self.launch_fields(&self.saved);
        self.project_saved(&mut fields, profile);
        value.set("saved", Value::Object(fields));
        digest_value(&Value::Object(value))
    }

    pub fn legacy_matches(&self, original: &str) -> bool {
        self.launch_digest() == original
            || self
                .before_nested_id()
                .is_some_and(|saved| self.launch_of(&saved) == original)
    }

    fn before_nested_id(&self) -> Option<Object> {
        let profile = self
            .protocol
            .thread
            .profile
            .filter(|profile| *profile == Profile::NestedResume)?;
        let (field, key) = profile.binding()?;
        let mut config = object(self.saved.get(field)?)?.clone();
        if !truthy(&config.remove_named(key)?) {
            return None;
        }
        let mut saved = self.saved.clone();
        saved.set(field, Value::Object(config));
        profile.read_from(&saved).is_none().then_some(saved)
    }

    fn launch_of(&self, saved: &Object) -> String {
        let mut value = self.employee.clone();
        value.set("saved", Value::Object(self.launch_fields(saved)));
        digest_value(&Value::Object(value))
    }

    fn launch_fields(&self, saved: &Object) -> Object {
        let mut saved = saved.clone();
        self.protocol.thread.apply(&mut saved);
        let mut fields = Object::default();
        for key in RECIPE_FIELDS {
            fields.set(key, saved.get(key).cloned().unwrap_or(Value::Null));
        }
        if fields.get("runtimeThreads") == Some(&Value::Null) {
            fields.set("runtimeThreads", Value::Object(Object::default()));
        }
        fields
    }

    fn project_saved(&self, fields: &mut Object, profile: Profile) {
        match self.saved.get("mode") {
            None | Some(Value::Null) => self.claude_default(fields),
            Some(Value::String(mode)) if mode.iter().copied().eq("claude".encode_utf16()) => {
                self.claude_default(fields)
            }
            _ => {
                fields.remove_named("claudeMode");
                fields.remove_named("allowedTools");
            }
        }
        for key in ["runtimeThreads", "resumeSessionId", "claudeSessionChain"] {
            fields.remove_named(key);
        }
        if let Some((field, key)) = profile.binding() {
            let projected = without_native(fields.get(field), key);
            fields.set(field, projected.map_or(Value::Null, Value::Object));
        }
    }

    fn claude_default(&self, fields: &mut Object) {
        if fields.get("claudeMode") == Some(&Value::Null)
            && let Some(mode) = &self.protocol.claude_mode
        {
            fields.set("claudeMode", Value::String(mode.encode_utf16().collect()));
        }
    }
}

pub fn runtime_recipe_digest(wire: &str, profile: Option<Profile>) -> Result<String, ParseError> {
    Ok(projected_recipe_digest(js_json::parse(wire, 128)?, profile))
}

pub(crate) fn projected_recipe_digest(recipe: Value, profile: Option<Profile>) -> String {
    digest_value(&project_recipe(recipe, profile))
}

fn project_recipe(value: Value, profile: Option<Profile>) -> Value {
    let Some(profile) = profile else { return value };
    let Value::Object(mut value) = value else {
        return value;
    };
    value.remove_named("runtimeThreads");
    if let Some((field, key)) = profile.binding()
        && let Some(Value::Object(configs)) = value.get("configs")
    {
        value.set(
            "configs",
            Value::Object(project_configs(configs.clone(), field, key)),
        );
    }
    Value::Object(value)
}

fn project_configs(mut configs: Object, field: &str, key: &str) -> Object {
    if let Some(projected) = without_native(configs.get(field), key) {
        configs.set(field, Value::Object(projected));
    } else {
        configs.remove_named(field);
    }
    configs
}

fn without_native(value: Option<&Value>, key: &str) -> Option<Object> {
    let mut projected = object(value?)?.clone();
    projected.remove_named(key);
    (!projected.is_empty()).then_some(projected)
}
