//! Match installed Codex hooks against the native managed recipe.
use super::recipe::Recipe;
use crate::js_json::{self, Object, Value};
use reverie_core::chat_message;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub const MAX_HOOKS_BYTES: u64 = 1024 * 1024;

fn event_label(name: &str) -> Option<&'static str> {
    match name {
        "PreToolUse" => Some("pre_tool_use"),
        "PermissionRequest" => Some("permission_request"),
        "PostToolUse" => Some("post_tool_use"),
        "PreCompact" => Some("pre_compact"),
        "PostCompact" => Some("post_compact"),
        "SessionStart" => Some("session_start"),
        "UserPromptSubmit" => Some("user_prompt_submit"),
        "SubagentStart" => Some("subagent_start"),
        "SubagentStop" => Some("subagent_stop"),
        "Stop" => Some("stop"),
        _ => None,
    }
}

fn string(value: Option<&Value>) -> Option<&[u16]> {
    if let Some(Value::String(text)) = value {
        return Some(text);
    }
    None
}

fn values(value: Option<&Value>) -> &[Value] {
    if let Some(Value::Array(values)) = value {
        return values;
    }
    &[]
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn timeout(handler: &Object) -> Option<f64> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    match handler.get("timeout") {
        None => Some(600.0),
        Some(Value::Number(value))
            if (0.0..=MAX_SAFE_INTEGER).contains(value) && value.fract() == 0.0 =>
        {
            Some(value.max(1.0))
        }
        _ => None,
    }
}

fn normalize_handler(value: &Value) -> Option<Object> {
    let Value::Object(handler) = value else {
        return None;
    };
    let command = string(handler.get("command"))?;
    if handler.get("type") != Some(&text("command"))
        || chat_message::trim(command).is_empty()
        || [
            "commandWindows",
            "command_windows",
            "additionalContextLimit",
            "env",
        ]
        .iter()
        .any(|key| handler.get(key).is_some())
    {
        return None;
    }
    let asynchronous = match handler.get("async") {
        None => false,
        Some(Value::Bool(value)) => *value,
        _ => return None,
    };
    let mut normalized = Object::default();
    normalized.set("type", text("command"));
    normalized.set("command", Value::String(command.to_vec()));
    normalized.set("timeout", Value::Number(timeout(handler)?));
    normalized.set("async", Value::Bool(asynchronous));
    if let Some(status) = handler.get("statusMessage") {
        let _ = string(Some(status))?;
        normalized.set("statusMessage", status.clone());
    }
    Some(normalized)
}

fn fingerprint(label: &'static str, matcher: Option<&Value>, handler: &Value) -> Option<String> {
    let mut value = Object::default();
    value.set("event_name", text(label));
    value.set(
        "hooks",
        Value::Array(vec![Value::Object(normalize_handler(handler)?)]),
    );
    match matcher {
        None | Some(Value::Null) => {}
        Some(matcher @ Value::String(_)) => value.set("matcher", matcher.clone()),
        _ => return None,
    }
    let mut normalized = String::new();
    js_json::stringify_sorted(&Value::Object(value), &mut normalized);
    Some(format!(
        "sha256:{:x}",
        Sha256::digest(normalized.as_bytes())
    ))
}

fn visit_groups(
    groups: &Value,
    label: &'static str,
    visit: &mut impl FnMut(&'static str, usize, usize, String),
) {
    for (group_index, group) in values(Some(groups)).iter().enumerate() {
        let Value::Object(group) = group else {
            continue;
        };
        for (index, handler) in values(group.get("hooks")).iter().enumerate() {
            if let Some(hash) = fingerprint(label, group.get("matcher"), handler) {
                visit(label, group_index, index, hash);
            }
        }
    }
}

fn visit_hooks(wire: &str, mut visit: impl FnMut(&'static str, usize, usize, String)) {
    let Ok(Value::Object(file)) = js_json::parse(wire, 128) else {
        return;
    };
    let Some(Value::Object(events)) = file.get("hooks") else {
        return;
    };
    for (event, groups) in events.entries() {
        if let Some(label) = String::from_utf16(event)
            .ok()
            .and_then(|name| event_label(&name))
        {
            visit_groups(groups, label, &mut visit);
        }
    }
}

/// File data provides positions and content. The generated recipe supplies the allowlist.
pub fn classify(wire: &str, hooks_paths: &[Vec<u16>], recipe: &Recipe<'_>) -> String {
    if wire.len() as u64 > MAX_HOOKS_BYTES || hooks_paths.iter().any(|path| !valid_absolute(path)) {
        return "{}".to_owned();
    }
    let Ok(recipe) = serde_json::to_string(recipe) else {
        return "{}".to_owned();
    };
    let mut managed = HashMap::<_, HashSet<_>>::new();
    visit_hooks(&recipe, |label, _, _, hash| {
        managed.entry(label).or_default().insert(hash);
    });
    let mut trust = Object::default();
    visit_hooks(wire, |label, group, index, hash| {
        if managed
            .get(label)
            .is_some_and(|hashes| hashes.contains(&hash))
        {
            let suffix = format!(":{label}:{group}:{index}")
                .encode_utf16()
                .collect::<Vec<_>>();
            for path in hooks_paths {
                let mut key = path.clone();
                key.extend(&suffix);
                trust.insert(key, text(&hash));
            }
        }
    });
    let mut output = String::new();
    js_json::stringify(&Value::Object(trust), &mut output);
    output
}

fn safe_units(text: &[u16]) -> bool {
    !text.iter().copied().any(|unit| matches!(unit, 0 | 10 | 13))
}

fn valid_absolute(path: &[u16]) -> bool {
    path.first() == Some(&u16::from(b'/')) && safe_units(path)
}

fn trusted_hash(hash: &[u16]) -> bool {
    let Ok(hash) = String::from_utf16(hash) else {
        return false;
    };
    hash.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn shell_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Render one launch-only Codex override for trusted hook positions.
pub fn trust_argument(wire: &str) -> Option<String> {
    let Value::Object(trust) = js_json::parse(wire, 128).ok()? else {
        return None;
    };
    let mut rendered = Vec::new();
    for (key, value) in trust.entries() {
        let Some(hash) = string(Some(value)).filter(|hash| trusted_hash(hash)) else {
            continue;
        };
        if !safe_units(key) {
            continue;
        }
        let mut entry = String::new();
        js_json::quote(&mut entry, key);
        entry.push_str("={trusted_hash=");
        js_json::quote(&mut entry, hash);
        entry.push('}');
        rendered.push(entry);
    }
    (!rendered.is_empty())
        .then(|| shell_literal(&format!("hooks.state={{{}}}", rendered.join(","))))
}

pub fn workspace_trust_argument(working_dir: &[u16]) -> Option<String> {
    if !valid_absolute(working_dir) {
        return None;
    }
    let mut value = "projects={".to_owned();
    js_json::quote(&mut value, working_dir);
    value.push_str("={trust_level=\"trusted\"}}");
    Some(shell_literal(&value))
}

#[cfg(test)]
mod tests;
