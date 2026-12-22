use super::*;
use crate::provider_launch::BLOCKED_ENVIRONMENT_KEYS;
use regex::Regex;
use std::sync::LazyLock;

const CLAUDE_EFFORT: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultracode"];
const CODEX_EFFORT: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[\p{L}\p{N}_/\-. ~]+\z").expect("fixed working directory pattern")
});
static ADVISOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:fable|opus|sonnet|claude-(?:fable|opus|sonnet)-[a-z0-9]+(?:-[a-z0-9]+)*)\z")
        .expect("fixed advisor pattern")
});

pub(super) fn launch(data: &Object, registry: &Object) -> Result<()> {
    let enabled = allowances(registry, "enabledModes");
    require(
        matches!(data.get("mode"), Some(Value::String(mode)) if enabled.contains(&mode.as_slice())),
        "The selected destination run mode is disabled",
    )?;
    optional_text(data, "subscriptionProfileId", 1, 64, profile_id)?;
    optional_text(data, "workingDir", 1, 1000, working_dir)?;
    optional_text(data, "employeeId", 1, 100, |_| true)?;
    optional_text(data, "name", 0, 100, |_| true)?;
    optional_text(data, "model", 0, 100, claude_model)?;
    optional_text(data, "effort", 1, 16, |text| in_list(text, CLAUDE_EFFORT))?;
    optional_text(data, "advisorModel", 1, 64, |text| {
        decoded_matches(text, |model| ADVISOR.is_match(model))
    })?;
    if let Some(env) = data.get("envOverrides") {
        environment(object(env).ok_or(INVALID)?, registry)?;
    }
    Ok(())
}

pub(super) fn normalize_codex(config: &Object) -> Result<Object> {
    optional_text(config, "model", 1, 100, |text| ascii(text, b"._-/"))?;
    optional_text(config, "resumeSessionId", 1, 100, |text| ascii(text, b"_-"))?;
    optional_text(config, "reasoningEffort", 1, 16, |text| {
        in_list(text, CODEX_EFFORT)
    })?;
    optional_text(config, "renderMode", 1, 16, |text| {
        in_list(text, &["scrollback", "hybrid"])
    })?;
    for key in ["dangerouslyBypassApprovals", "animations"] {
        require(
            config
                .get(key)
                .is_none_or(|value| matches!(value, Value::Bool(_))),
            INVALID,
        )?;
    }
    let mut result = Object::default();
    copy(
        &mut result,
        config,
        &[
            "model",
            "reasoningEffort",
            "resumeSessionId",
            "dangerouslyBypassApprovals",
            "animations",
        ],
    );
    result.set("renderMode", string("hybrid"));
    Ok(result)
}

fn environment(env: &Object, registry: &Object) -> Result<()> {
    let keys = allowances(registry, "envKeys");
    let prefixes = allowances(registry, "envPrefixes");
    for (key, value) in env.entries() {
        let allowed = !in_list(key, BLOCKED_ENVIRONMENT_KEYS)
            && (keys.iter().any(|exact| key == exact)
                || prefixes.iter().any(|prefix| key.starts_with(prefix)));
        require(
            allowed && matches!(value, Value::String(_)),
            "Invalid or blocked plan move environment override",
        )?;
    }
    Ok(())
}

fn allowances<'a>(registry: &'a Object, key: &str) -> Vec<&'a [u16]> {
    match registry.get(key) {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(|value| match value {
                Value::String(text) => Some(text.as_slice()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn optional_text(
    object: &Object,
    key: &str,
    min: usize,
    max: usize,
    valid: impl FnOnce(&[u16]) -> bool,
) -> Result<()> {
    require(object.get(key).is_none_or(|value| matches!(value, Value::String(text) if (min..=max).contains(&text.len()) && valid(text))), INVALID)
}

fn decoded_matches(text: &[u16], valid: impl FnOnce(&str) -> bool) -> bool {
    String::from_utf16(text).is_ok_and(|value| valid(&value))
}

fn in_list(text: &[u16], options: &[&str]) -> bool {
    options
        .iter()
        .any(|option| text.iter().copied().eq(option.encode_utf16()))
}

fn ascii(text: &[u16], extra: &[u8]) -> bool {
    text.iter().all(|&unit| {
        u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
    })
}

fn profile_id(text: &[u16]) -> bool {
    decoded_matches(text, |value| {
        value
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
            && value.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte)
            })
    })
}

fn working_dir(text: &[u16]) -> bool {
    decoded_matches(text, |path| {
        path.starts_with('/') && !path.contains("..") && PATH.is_match(path)
    })
}

fn claude_model(text: &[u16]) -> bool {
    text.is_empty()
        || (text
            .first()
            .is_some_and(|&unit| u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric()))
            && ascii(text, b"._-[]"))
}
