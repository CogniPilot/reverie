use super::*;
use crate::workspace_hook_settings::recipe::{ContextScripts, codex};

fn encoded(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[test]
fn fingerprints_match_the_recorded_codex_normalization() {
    for (event, matcher, wire, expected) in [
        (
            "session_start",
            None,
            r#"{"type":"command","command":"echo start","timeout":3}"#,
            "6606ce665e137da2d6c6c01f3dab4407dfa6adde39bbbe9a0727d944f153dd65",
        ),
        (
            "post_tool_use",
            Some(text("Bash")),
            r#"{"type":"command","command":"echo 'it''s' \"q\""}"#,
            "b3218cc4f9eb32eab4244548526d2a0f281ccedd8cb63e90ae2cc841b8db3232",
        ),
        (
            "post_tool_use",
            Some(text("Bash")),
            r#"{"type":"command","command":"echo two","async":true,"statusMessage":"Checking…"}"#,
            "05a86e34c84cc5e4099efdcb8cde136511301e20c6f41307268d85d4c01e8fab",
        ),
        (
            "stop",
            None,
            r#"{"type":"command","command":"echo stop","timeout":0}"#,
            "3948c5861dd1e074727de37cb8522c8d50c592a839aae2db6f8b7c1db3db2b03",
        ),
    ] {
        let handler = js_json::parse(wire, 128).unwrap();
        assert_eq!(
            fingerprint(event, matcher.as_ref(), &handler).as_deref(),
            Some(format!("sha256:{expected}").as_str())
        );
    }
    for wire in [
        r#"{"type":"mcp_tool","server":"s","tool":"t"}"#,
        r#"{"type":"command","command":"  "}"#,
        r#"{"type":"command","command":"x","commandWindows":"y"}"#,
        r#"{"type":"command","command":"x","timeout":-1}"#,
    ] {
        assert!(fingerprint("session_start", None, &js_json::parse(wire, 128).unwrap()).is_none());
    }
    assert!(event_label("SessionEnd").is_none());
    assert!(event_label("NotAnEvent").is_none());
}

#[test]
fn trusts_every_generated_hook_at_its_current_file_position_only() {
    let recipe = codex(&ContextScripts {
        memory: "memory",
        start: "start",
        submit: "submit",
        post_tool: "post",
    });
    let actual = serde_json::to_string(&recipe).unwrap();
    let paths = [
        encoded("/case/.codex/hooks.json"),
        encoded("/linked/case/.codex/hooks.json"),
    ];
    let trusted = classify(&actual, &paths, &recipe);
    let Value::Object(trusted) = js_json::parse(&trusted, 128).unwrap() else {
        unreachable!()
    };
    assert_eq!(trusted.entries().len(), 8);
    assert!(
        trusted
            .get("/case/.codex/hooks.json:session_start:1:0")
            .is_some()
    );
    let changed = actual.replace("node -e 'post'", "node -e 'edited'");
    let wire = classify(&changed, &paths, &recipe);
    assert!(!wire.contains(":post_tool_use:"));
    assert!(wire.contains(":user_prompt_submit:"));
    assert_eq!(classify(&actual, &[encoded("relative")], &recipe), "{}");
}

#[test]
fn renders_quoted_launch_only_overrides() {
    assert_eq!(
        workspace_trust_argument(&encoded("/workspace/a.b")).as_deref(),
        Some("'projects={\"/workspace/a.b\"={trust_level=\"trusted\"}}'")
    );
    assert!(workspace_trust_argument(&encoded("/case\nnext")).is_none());
    assert!(trust_argument(r#"{"key":"sha256:short"}"#).is_none());
}
