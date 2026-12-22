use super::*;
use serde_json::json;

const LEGACY: &str = include_str!("tests/legacy-recipes.json");

fn encoded(value: &Value) -> String {
    let mut output = String::new();
    js_json::stringify_sorted(value, &mut output);
    output
}

#[test]
fn reflects_existing_provider_recipes_and_refresh_digests_exactly() {
    let Value::Array(cases) = js_json::parse_unique(LEGACY, 128).unwrap() else {
        panic!("legacy recipe cases must be an array");
    };
    assert_eq!(cases.len(), 13);
    for (index, case) in cases.iter().enumerate() {
        let case = object(case).unwrap();
        let input = encoded(case.get("request").unwrap());
        let wire = render(&input).unwrap_or_else(|error| panic!("legacy case {index}: {error:?}"));
        let actual = js_json::parse_unique(&wire, 128).unwrap();
        assert_eq!(
            encoded(&actual),
            encoded(case.get("expected").unwrap()),
            "legacy case {index}"
        );
    }
}

fn launch() -> serde_json::Value {
    json!({
        "operation": "launch", "source": { "id": "a", "mode": "codex", "workingDir": "/workspace" },
        "account": { "id": "b", "provider": "openai", "configDir": "/account", "isDefault": false },
        "policy": {},
        "input": { "sessionId": "a", "employeeId": "agent", "fromAccount": "a", "toAccount": "b", "handoff": "Continue." },
        "registry": {
            "sourceProfile": "openai-account-v1", "targetProfile": "openai-account-v1",
            "sourceThread": "nested-resume-v1", "targetThread": "nested-resume-v1",
            "enabledModes": ["claude", "codex"],
            "envPrefixes": ["CODEX_"],
        },
    })
}

#[test]
fn verifies_the_captured_template_before_returning_resolved_launch_data() {
    let mut request = launch();
    request["operation"] = json!("boxed");
    request["boxed"] = json!({ "sessionId": "new", "at": 2, "context": { "kind": "template", "sourceState": "running" } });
    let wire: serde_json::Value =
        serde_json::from_str(&render(&request.to_string()).unwrap()).unwrap();
    request["boxed"]["context"] = json!({ "kind": "resolved", "nativeId": "verified-thread" });
    request["boxed"]["expectedTemplateDigest"] = wire["templateDigest"].clone();
    assert!(render(&request.to_string()).is_ok());
    request["input"]["model"] = json!("new-model");
    assert_eq!(
        render(&request.to_string()).unwrap_err().reason(),
        "The selected target recipe changed"
    );
}

#[test]
fn rejects_unqualified_modes_and_never_carries_history_to_another_provider() {
    let mut request = launch();
    request["registry"]["enabledModes"] = json!(["claude"]);
    assert_eq!(
        render(&request.to_string()).unwrap_err().reason(),
        "The selected destination run mode is disabled"
    );
    request["registry"]["enabledModes"] = json!(["claude", "codex"]);
    request["source"]["mode"] = json!("custom-codex");
    assert_eq!(
        render(&request.to_string()).unwrap_err().reason(),
        UNSUPPORTED
    );
    request["source"]["mode"] = json!("codex");
    request["account"]["provider"] = json!("anthropic");
    request["registry"]["targetProfile"] = json!("anthropic-account-v1");
    request["registry"]["envKeys"] = json!(["CLAUDE_CONFIG_DIR"]);
    request["operation"] = json!("boxed");
    request["boxed"] = json!({ "sessionId": "new", "at": 2, "context": { "kind": "resolved", "nativeId": "other-provider-thread" } });
    assert_eq!(
        render(&request.to_string()).unwrap_err().reason(),
        "A different provider cannot inherit a native identifier"
    );
}

#[test]
fn applies_the_environment_hard_floor_even_with_broad_registry_allowances() {
    let mut request = launch();
    request["operation"] = json!("refresh-digest");
    request["input"]["fromAccount"] = json!("b");
    request["input"]["purpose"] = json!("runtime-refresh");
    request["registry"]["envPrefixes"] = json!([""]);
    request["policy"]["envOverrides"] = json!({ "LD_PRELOAD": "/unapproved/module" });
    request["input"]["runtimeDigest"] =
        serde_json::from_str(&render(&request.to_string()).unwrap()).unwrap();
    request["operation"] = json!("launch");
    assert_eq!(
        render(&request.to_string()).unwrap_err().reason(),
        "Invalid or blocked plan move environment override"
    );
}
