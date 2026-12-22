//! Location and environment of a plan's fixed, private provider generation.
use super::{Provider, plan_uuid};
use crate::js_json::{self, Value};
use reverie_core::ids::ContainerId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Selection {
    operation_id: String,
    projection_digest: String,
    provider: Provider,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Placement {
    operation_id: String,
    projection_digest: String,
    provider: Provider,
    container_id: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paths {
    generation: String,
    config_dir: String,
    identity_file: String,
}

impl Paths {
    pub fn identity_file(&self) -> &str {
        &self.identity_file
    }
}

pub fn generation_name(projection: &str) -> String {
    format!("generation-{projection}")
}

pub fn generation_paths(selection: &str) -> Option<Paths> {
    if selection.len() > 1024 {
        return None;
    }
    let placement: Placement = serde_json::from_str(selection).ok()?;
    let container = ContainerId::parse(&placement.container_id).ok()?;
    let root = generation_root(&placement.operation_id, &placement.projection_digest)?;
    Some(Paths {
        config_dir: format!("{root}/{}", placement.provider.directory()),
        identity_file: identity_in_generation(&root, &container),
        generation: root,
    })
}

pub(crate) fn identity_file(operation: &str, projection: &str, container: &str) -> Option<String> {
    let container = ContainerId::parse(container).ok()?;
    let root = generation_root(operation, projection)?;
    Some(identity_in_generation(&root, &container))
}

fn identity_in_generation(root: &str, container: &ContainerId) -> String {
    format!("{root}/worker-identity-{}", container.as_str())
}

fn generation_root(operation: &str, projection: &str) -> Option<String> {
    (plan_uuid(operation) && ContainerId::parse(projection).is_ok()).then(|| {
        format!(
            "/home/agent/.reverie/plan-moves/{operation}/{}",
            generation_name(projection)
        )
    })
}

pub fn destination_environment(selection: &str, inherited: &str) -> Option<String> {
    if selection.len() > 1024 {
        return None;
    }
    let selection: Selection = serde_json::from_str(selection).ok()?;
    let root = generation_root(&selection.operation_id, &selection.projection_digest)?;
    let mut entries = inherited_tools(inherited)?;
    let name = selection.provider.config_variable();
    let config = format!("{name}={root}/{}", selection.provider.directory());
    entries.push(Value::String(config.encode_utf16().collect()));
    let mut wire = String::new();
    js_json::stringify(&Value::Array(entries), &mut wire);
    Some(wire)
}

fn inherited_tools(wire: &str) -> Option<Vec<Value>> {
    const MAX_ENTRIES: usize = 512;
    const MAX_UNITS: usize = 16_384;
    // An escaped UTF-16 unit occupies at most six bytes on the paired wire.
    if wire.len() > MAX_ENTRIES * (6 * MAX_UNITS + 3) + 2 {
        return None;
    }
    let Value::Array(entries) = js_json::parse(wire, 2).ok()? else {
        return None;
    };
    if entries.len() > MAX_ENTRIES {
        return None;
    }
    let mut seen = HashSet::new();
    let mut tools = Vec::new();
    for entry in entries {
        let Value::String(units) = &entry else {
            return None;
        };
        let name = variable_name(units)?;
        let retain = !routes_account(&name);
        if units.len() > MAX_UNITS || units.contains(&0) || !seen.insert(name) {
            return None;
        }
        if retain {
            tools.push(entry);
        }
    }
    Some(tools)
}

fn variable_name(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|unit| *unit == u16::from(b'='))?;
    let name = String::from_utf16(&units[..end]).ok()?;
    let mut bytes = name.bytes();
    let first = bytes.next()?;
    (matches!(first, b'A'..=b'Z' | b'a'..=b'z' | b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
    .then_some(name)
}

pub fn routes_account(name: &str) -> bool {
    matches!(
        name,
        "CLAUDE_CONFIG_DIR"
            | "CODEX_HOME"
            | "CODEX_API_KEY"
            | "ANTHROPIC_API_KEY"
            | "ANTHROPIC_AUTH_TOKEN"
            | "ANTHROPIC_BASE_URL"
            | "ANTHROPIC_CUSTOM_HEADERS"
            | "OPENAI_API_KEY"
            | "OPENAI_BASE_URL"
            | "OPENAI_ORGANIZATION"
            | "OPENAI_ORG_ID"
            | "OPENAI_PROJECT_ID"
            | "CLAUDE_CODE_API_KEY"
            | "CLAUDE_CODE_OAUTH_TOKEN"
            | "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR"
            | "CLAUDE_CODE_USE_BEDROCK"
            | "CLAUDE_CODE_USE_VERTEX"
            | "CLAUDE_CODE_USE_FOUNDRY"
            | "CLAUDE_CODE_SKIP_BEDROCK_AUTH"
            | "CLAUDE_CODE_SKIP_VERTEX_AUTH"
            | "CLAUDE_CODE_SKIP_FOUNDRY_AUTH"
            | "REVERIE_WORKER_IDENTITY_FILE"
            | "REVERIE_SESSION_ID"
            | "REVERIE_DOCKER_OPERATION_ID"
            | "REVERIE_HOOK_GENERATION"
            | "REVERIE_WORKER"
            | "REVERIE_WORKER_SOCKET"
            | "REVERIE_WORKER_VIEWER_SOCKET"
    ) || name.starts_with("ANTHROPIC_FOUNDRY_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OPERATION: &str = "11111111-1111-4111-8111-111111111111";

    #[test]
    fn target_paths_can_only_name_the_selected_plan_generation() {
        let mut selection = json!({
            "operationId":OPERATION,
            "projectionDigest":"a".repeat(64),
            "containerId":"b".repeat(64),
            "provider":"openai",
        });
        let paths = generation_paths(&selection.to_string()).unwrap();
        assert_eq!(paths.config_dir, format!("{}/codex", paths.generation));
        assert_eq!(
            paths.identity_file,
            format!("{}/worker-identity-{}", paths.generation, "b".repeat(64))
        );
        selection["containerId"] = json!("../../outside");
        assert!(generation_paths(&selection.to_string()).is_none());
    }

    #[test]
    fn environment_clears_inherited_provider_credentials_and_keeps_tool_values_exact() {
        let selection = json!({"operationId": OPERATION, "projectionDigest":"a".repeat(64), "provider":"anthropic"});
        let root = generation_root(OPERATION, &"a".repeat(64)).unwrap();
        let source = r#"["PATH=/bin","CODEX_HOME=/source","OPENAI_API_KEY=source","ANTHROPIC_FOUNDRY_REGION=source","TOOL=\ud800=a"]"#;
        let result = destination_environment(&selection.to_string(), source).unwrap();
        assert_eq!(
            result,
            format!(r#"["PATH=/bin","TOOL=\ud800=a","CLAUDE_CONFIG_DIR={root}/claude"]"#)
        );
        for bad in [
            r#"["X=1","X=2"]"#,
            r#"["X=\u0000"]"#,
            r#"["1-invalid=1"]"#,
            r#"["missing-equals"]"#,
        ] {
            assert!(destination_environment(&selection.to_string(), bad).is_none());
        }
    }
}
