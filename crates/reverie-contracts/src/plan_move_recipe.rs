//! Construct provider launch data from the selected account and saved source.
//! A recipe describes the target and supplies no launch or reservation authority.
use crate::{
    docker_worker_selection::digest_value,
    js_json::{self, Object, Value, truthy},
    native_thread::{Profile, object},
};
use reverie_core::chat_message::trim;

mod boxed;
#[cfg(test)]
mod tests;
mod validation;

const INVALID: &str = "Invalid plan move recipe data";
const UNSUPPORTED: &str =
    "Custom harnesses and other session types cannot move plans in this version";
const REFRESH_CHANGED: &str = "The selected runtime or account changed before refresh";
const MAX_BYTES: usize = 1024 * 1024;
type Result<T> = std::result::Result<T, RecipeError>;

#[derive(Debug)]
pub struct RecipeError(String);

impl RecipeError {
    pub fn reason(self) -> String {
        self.0
    }
}

impl From<&'static str> for RecipeError {
    fn from(value: &'static str) -> Self {
        Self(value.to_owned())
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Provider {
    Claude,
    Codex,
}

struct Request<'a> {
    source: &'a Object,
    account: &'a Object,
    policy: &'a Object,
    registry: &'a Object,
}

impl<'a> Request<'a> {
    fn from_data(data: &'a Object, account: &'a Object) -> Result<Self> {
        Ok(Self {
            source: child(data, "source")?,
            account,
            policy: child(data, "policy")?,
            registry: child(data, "registry")?,
        })
    }
}

/// The stock profile names and environment allowances are observations of the
/// caller's installed registry. Raw user input cannot select those observations.
pub fn render(wire: &str) -> Result<String> {
    if wire.len() > MAX_BYTES {
        return Err(INVALID.into());
    }
    let wire = js_json::parse_unique(wire, 128).map_err(|_| INVALID)?;
    let data = object(&wire).ok_or(INVALID)?;
    let request = Request::from_data(data, child(data, "account")?)?;
    let result = match scalar(data, "operation").as_deref() {
        Some("refresh-digest") => string(&request.refresh_digest()?),
        Some("launch") => Value::Object(request.launch(child(data, "input")?, true)?.data),
        Some("boxed") => boxed::render(&request, child(data, "input")?, child(data, "boxed")?)?,
        _ => return Err(INVALID.into()),
    };
    let mut output = String::new();
    js_json::stringify(&result, &mut output);
    Ok(output)
}

/// Immutable recipe facts selected for a reservation. This uses the same
/// boxed renderer that subsequently checks the resolved launch.
pub(crate) struct ReservationTemplate {
    pub(crate) digest: String,
    pub(crate) model: Option<Value>,
}

pub(crate) fn reservation_template(
    data: &Object,
    account: &Object,
    input: &Object,
    boxed: &Object,
) -> Result<ReservationTemplate> {
    let request = Request::from_data(data, account)?;
    boxed::reservation(&request, input, boxed)
}

struct Launch {
    data: Object,
    provider: Provider,
    same_provider: bool,
}

impl Request<'_> {
    fn source_provider(&self) -> Option<Provider> {
        Provider::from_profile(scalar(self.registry, "sourceProfile").as_deref())
            .filter(|provider| is(self.source, "mode", provider.mode()))
    }

    fn target_provider(&self) -> Result<Provider> {
        Provider::from_profile(scalar(self.registry, "targetProfile").as_deref())
            .filter(|provider| is(self.account, "provider", provider.name()))
            .ok_or_else(|| "Choose a plan with a supported harness".into())
    }

    fn launch(&self, input: &Object, local: bool) -> Result<Launch> {
        require(
            matches!(self.source.get("id"), Some(Value::String(_)))
                && self.source.get("id") == input.get("sessionId"),
            "The source session changed",
        )?;
        if local {
            require(
                !["remote", "docker", "customModel"]
                    .iter()
                    .any(|key| present(self.source, key)),
                "Remote, container and custom-model sessions cannot move plans in this version",
            )?;
        }
        let source = self.source_provider().ok_or_else(|| {
            RecipeError(
                scalar(self.registry, "sourceRefusal").unwrap_or_else(|| UNSUPPORTED.to_owned()),
            )
        })?;
        let provider = self.target_provider()?;
        let same_provider = source == provider;
        require(
            !present(input, "targetMode") || is(input, "targetMode", provider.mode()),
            "The destination harness changed; request a new move",
        )?;
        require(
            matches!(input.get("handoff"), Some(Value::String(text)) if !trim(text).is_empty()),
            "A fresh cross-account session requires a handoff",
        )?;
        let refresh = is(input, "purpose", "runtime-refresh");
        if refresh {
            self.require_refresh(input, source, same_provider)?;
        }
        let mut data = self.login(provider, refresh)?;
        copy(&mut data, input, &["employeeId"]);
        copy(&mut data, self.source, &["name", "workingDir"]);
        data.set("mode", string(provider.mode()));
        provider.add_launch_config(&mut data, self.source, input, same_provider)?;
        validation::launch(&data, self.registry)?;
        Ok(Launch {
            data,
            provider,
            same_provider,
        })
    }

    fn require_refresh(&self, input: &Object, source: Provider, same: bool) -> Result<()> {
        require(
            same && input.get("fromAccount") == input.get("toAccount")
                && input.get("toAccount") == self.account.get("id")
                && input
                    .get("model")
                    .is_none_or(|model| Some(model) == source.model(self.source)),
            REFRESH_CHANGED,
        )?;
        require(
            is(input, "runtimeDigest", &self.refresh_digest()?),
            REFRESH_CHANGED,
        )
    }

    fn refresh_digest(&self) -> Result<String> {
        let provider = self
            .source_provider()
            .ok_or("Runtime refresh requires a supported account replacement profile")?;
        let mut account = Object::default();
        copy(
            &mut account,
            self.account,
            &[
                "id",
                "provider",
                "profileId",
                "configDir",
                "realDir",
                "isDefault",
            ],
        );
        let mut selected = Object::default();
        copy(
            &mut selected,
            self.source,
            &["mode", "workingDir", "subscriptionProfile"],
        );
        copy(&mut selected, self.policy, &["niceConfig"]);
        selected.set("account", Value::Object(account));
        selected.set(
            "envOverrides",
            self.policy
                .get("envOverrides")
                .filter(|value| **value != Value::Null)
                .cloned()
                .unwrap_or(Value::Object(Object::default())),
        );
        match provider {
            Provider::Claude => {
                copy(
                    &mut selected,
                    self.source,
                    &["model", "effort", "advisorModel"],
                );
                copy(&mut selected, self.policy, &["claudeMode", "allowedTools"]);
            }
            Provider::Codex => {
                let mut config = codex_config(self.source)?;
                let normalized = validation::normalize_codex(&config)?;
                overlay(&mut config, &normalized);
                config.remove_named("resumeSessionId");
                selected.set("codexConfig", Value::Object(config));
            }
        }
        Ok(digest_value(&Value::Object(selected)))
    }

    fn login(&self, provider: Provider, refresh: bool) -> Result<Object> {
        let selected_profile = self.account.get("profileId").filter(|value| truthy(value));
        let restored_profile = self
            .source
            .get("subscriptionProfile")
            .and_then(object)
            .and_then(|profile| profile.get("id"))
            .filter(|value| **value != Value::Null);
        let profile = if refresh {
            restored_profile.or(selected_profile)
        } else {
            selected_profile
        };
        let mut result = Object::default();
        if let Some(profile) = profile.filter(|value| truthy(value)) {
            result.set("subscriptionProfileId", profile.clone());
        }
        if refresh || !present(&result, "subscriptionProfileId") {
            result.set(
                "envOverrides",
                Value::Object(self.login_env(provider, refresh, &result)?),
            );
        }
        Ok(result)
    }

    fn login_env(&self, provider: Provider, refresh: bool, selected: &Object) -> Result<Object> {
        let mut env = Object::default();
        let profile_owns_login = present(selected, "subscriptionProfileId");
        if !profile_owns_login && !present(self.account, "isDefault") {
            let path = self.account.get("configDir").ok_or(INVALID)?;
            env.set(provider.login_key(), path.clone());
        }
        if refresh
            && let Some(overrides) = self
                .policy
                .get("envOverrides")
                .filter(|value| **value != Value::Null)
        {
            overlay(&mut env, object(overrides).ok_or(INVALID)?);
        }
        if profile_owns_login {
            for key in ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "XDG_DATA_HOME"] {
                env.remove_named(key);
            }
        }
        Ok(env)
    }
}

impl Provider {
    fn from_profile(name: Option<&str>) -> Option<Self> {
        match name {
            Some("anthropic-account-v1") => Some(Self::Claude),
            Some("openai-account-v1") => Some(Self::Codex),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "anthropic",
            Self::Codex => "openai",
        }
    }

    fn mode(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    fn login_key(self) -> &'static str {
        match self {
            Self::Claude => "CLAUDE_CONFIG_DIR",
            Self::Codex => "CODEX_HOME",
        }
    }

    fn thread(self) -> Profile {
        match self {
            Self::Claude => Profile::ConversationChain,
            Self::Codex => Profile::NestedResume,
        }
    }

    fn model(self, source: &Object) -> Option<&Value> {
        match self {
            Self::Claude => source.get("model"),
            Self::Codex => source.get("codexConfig").and_then(object)?.get("model"),
        }
    }

    fn add_launch_config(
        self,
        data: &mut Object,
        source: &Object,
        input: &Object,
        same: bool,
    ) -> Result<()> {
        match self {
            Self::Claude if same => {
                copy(data, source, &["model", "effort", "advisorModel"]);
                if let Some(model) = input.get("model").filter(|value| **value != Value::Null) {
                    data.set("model", model.clone());
                }
            }
            Self::Codex => {
                let mut config = if same {
                    codex_config(source)?
                } else {
                    Object::default()
                };
                config.remove_named("resumeSessionId");
                if same && let Some(model) = input.get("model").filter(|value| truthy(value)) {
                    config.set("model", model.clone());
                }
                data.set(
                    "codexConfig",
                    Value::Object(validation::normalize_codex(&config)?),
                );
            }
            Self::Claude => {}
        }
        Ok(())
    }
}

fn codex_config(source: &Object) -> Result<Object> {
    source
        .get("codexConfig")
        .filter(|value| **value != Value::Null)
        .map_or_else(
            || Ok(Object::default()),
            |value| object(value).cloned().ok_or_else(|| INVALID.into()),
        )
}

fn copy(target: &mut Object, source: &Object, keys: &[&str]) {
    for key in keys {
        if let Some(value) = source.get(key) {
            target.set(key, value.clone());
        }
    }
}

fn overlay(target: &mut Object, source: &Object) {
    for (key, value) in source.entries() {
        target.insert(key.clone(), value.clone());
    }
}

fn child<'a>(source: &'a Object, key: &str) -> Result<&'a Object> {
    source
        .get(key)
        .and_then(object)
        .ok_or_else(|| INVALID.into())
}

fn scalar(source: &Object, key: &str) -> Option<String> {
    match source.get(key)? {
        Value::String(units) => String::from_utf16(units).ok(),
        _ => None,
    }
}

fn present(source: &Object, key: &str) -> bool {
    source.get(key).is_some_and(truthy)
}

fn is(source: &Object, key: &str, expected: &str) -> bool {
    matches!(source.get(key), Some(Value::String(text)) if text.iter().copied().eq(expected.encode_utf16()))
}

fn string(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

fn require(check: bool, refusal: &'static str) -> Result<()> {
    check.then_some(()).ok_or_else(|| refusal.into())
}
