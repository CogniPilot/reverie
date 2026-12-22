use super::*;
use serde_json::json;

#[test]
fn selected_account_ids_are_data_never_path_components() {
    assert!(valid_account("profile.example/account@example.test 😀"));
    assert!(!valid_account("bad\naccount"));
    assert!(!valid_account(&"x".repeat(101)));
}

fn selection(provider: &str, context: serde_json::Value) -> serde_json::Value {
    json!({
        "operationId": "11111111-1111-4111-8111-111111111111",
        "sessionId": "22222222-2222-4222-8222-222222222222",
        "accountId": "synthetic-account",
        "provider": provider,
        "context": context,
    })
}

fn codex_context() -> serde_json::Value {
    let native_id = "33333333-3333-4333-8333-333333333333";
    json!({
        "source": { "kind": "intake", "dev": "12", "ino": "34" },
        "roles": ["codex-sessions"],
        "conversation": {
            "nativeId": native_id,
            "relative": ["sessions", "café", format!("rollout-{native_id}.jsonl")],
            "sha256": "d".repeat(64),
        },
    })
}

#[test]
fn office_and_worker_keep_the_original_material_and_payload_fingerprints() {
    let cases = [
        (
            selection(
                "anthropic",
                json!({"source":{"kind":"none"},"roles":[],"conversation":null}),
            ),
            "ce0de0093ebf14866857014b04c7f665291be3beff633c2a9433e5a5c716bdf1",
            "bc3b8295045d34db4be6fc8695248f82935b3012e08f4febb946a0528bcc68f7",
            "3c6ee4d8aeddc26429b1d14f5613cd06cfb221a1a4373a192807a0795fd5f052",
            508,
        ),
        (
            selection("openai", codex_context()),
            "b78233062bab1391b2d1862e3b1897440c99a7521c1ab104a9d5f69e06515525",
            "a807b927a30942c7e1b34b140ff22069cb8ac80473cef35625abeed5e808856b",
            "4141edbfa07175ef820a5038f0defe40790c51fc38b24312c02e26029bbe61ae",
            753,
        ),
    ];
    let auth = "{ \"synthetic\": \"café 🛠\", \"test\": true }\r\n";
    let auth_digest = digest(auth.as_bytes());
    assert_eq!(
        auth_digest,
        "d34bd247baa78f2ae1f9e9a248563f0b20831094db2f20ee5ef900ee775136ad"
    );
    for (session, projection, context, expected_payload, size) in cases {
        let session = session.to_string();
        let material = project(&session, auth_digest.clone()).unwrap();
        assert_eq!(material.projection_digest, projection);
        assert_eq!(material.context_input_digest, context);
        let token = format!("synthetic.{}", "e".repeat(64));
        let wire = payload(&session, "c".repeat(64), auth.to_owned(), token).unwrap();
        assert_eq!(wire.len(), size);
        assert_eq!(digest(wire.as_bytes()), expected_payload);
        let decoded = Payload::parse(wire.as_bytes(), expected_payload).unwrap();
        assert_eq!(Material::from_payload(&decoded), material.material);
        assert_eq!(decoded.auth, auth);
    }
}

#[test]
fn the_office_requires_bound_provider_context_and_private_json_without_echoing_it() {
    let short = selection("openai", codex_context());
    let mismatched = selection("anthropic", codex_context()).to_string();
    let auth = "synthetic-text-that-must-never-appear-in-an-error";
    let token = format!("synthetic.{}", "e".repeat(64));
    let bad = payload(&short.to_string(), "c".repeat(64), auth.to_owned(), token).unwrap_err();
    assert_eq!(bad.phase(), "payload-auth-json");
    assert!(!format!("{bad:?}").contains(auth));
    assert!(matches!(
        project(&mismatched, "d".repeat(64)),
        Err(Error("context-provider"))
    ));

    let mut invalid = short;
    invalid["accountId"] = json!("selected/with-a-path");
    assert!(matches!(
        project(&invalid.to_string(), "d".repeat(64)),
        Err(Error("selection-scope"))
    ));
}
