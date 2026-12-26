use super::*;
use reverie_contracts::js_json::parse;

fn record(wire: &str) -> Object {
    let Value::Object(record) = parse(wire, 128).unwrap() else {
        panic!("fixture must be an object");
    };
    record
}

#[test]
fn the_surviving_pane_keeps_its_identity_and_observations() {
    let mux = record(
        r#"{"sessionId":"old","muxName":"reverie-old","name":"mux name","mode":"grok",
            "workingDir":"/pane","createdAt":17,"owner":"pane-owner","discovered":true}"#,
    );
    let saved = record(
        r#"{"id":"old","name":"manual \ud801","nameSource":"manual","mode":"claude",
            "workingDir":"/saved","createdAt":22,"owner":"saved-owner","parentSessionId":"parent",
            "grokConfig":{"continueSession":"conversation"},"codexConfig":{"resumeSessionId":"other"},
            "openCodeConfig":{"resumeSessionId":"kept"},"ompConfig":{"resumeSessionId":"different"},
            "__envOverrides":{"KEY":"original"},"__attachmentHistory":[{"externalPath":"/private"}],
            "attachmentHistory":[{"fileName":"public"}],"providerDispatchHeld":true,
            "terminalInputHeld":true,"viewerInputHeld":true,"promptCache":{"checkedAt":9},
            "claudeSessionChain":["earlier","later"],"lastSubmitAt":13,"lastActivityAt":14}"#,
    );
    let expected = record(
        r#"{"id":"old","name":"manual \ud801","nameSource":"manual","mode":"grok",
            "workingDir":"/pane","createdAt":17,"owner":"pane-owner","parentSessionId":"parent",
            "discoveredMuxSession":true,"grokConfig":{"continueSession":"conversation"},
            "openCodeConfig":{"resumeSessionId":"kept"},"envOverrides":{"KEY":"original"},
            "attachmentHistory":[{"externalPath":"/private"}],"providerDispatchHeld":true,
            "terminalInputHeld":true,"viewerInputHeld":true,"promptCache":{"checkedAt":9},
            "claudeSessionChain":["earlier","later"],"lastSubmitAt":13,"lastActivityAt":14}"#,
    );

    let config = surviving_pane(&mux, &saved, false).unwrap();
    assert_eq!(config.len(), expected.len());
    for (key, value) in expected.entries() {
        assert_eq!(config.get_units(key), Some(value), "field {key:?}");
    }
}

#[test]
fn legacy_fallbacks_preserve_the_saved_owner_and_configured_resume_codec() {
    let mux = record(
        r#"{"sessionId":"old","muxName":"reverie-old","mode":"custom","workingDir":"/ws",
            "createdAt":0,"owner":null,"docker":null}"#,
    );
    let saved = record(
        r#"{"name":"","owner":"saved-owner","docker":{"hostId":"original"},
            "createdAt":22,"codexConfig":{"resumeSessionId":"resume"},
            "__attachmentHistory":null,"attachmentHistory":[{"fileName":"public"}]}"#,
    );
    let config = surviving_pane(&mux, &saved, true).unwrap();
    assert_eq!(config.get("name"), mux.get("muxName"));
    for key in [
        "owner",
        "docker",
        "createdAt",
        "codexConfig",
        "attachmentHistory",
    ] {
        assert_eq!(config.get(key), saved.get(key));
    }
    assert!(
        surviving_pane(&mux, &saved, false)
            .unwrap()
            .get("codexConfig")
            .is_none()
    );
}

#[test]
fn boot_refuses_remote_and_retired_panes_while_reboot_omits_runtime_observations() {
    let mux =
        record(r#"{"sessionId":"old","muxName":"reverie-old","mode":"shell","workingDir":"/ws"}"#);
    let saved = record(
        r#"{"id":"old","workingDir":"/ws","nativePlanRetiredBy":"move","status":"stopped",
            "pid":null,"providerDispatchHeld":true,"terminalInputHeld":true,
            "docker":{"hostId":"boxed-runtime","engine":"docker","continuation":{}},
            "__envOverrides":{"KEY":"old"},"lastActivityAt":31}"#,
    );
    assert!(surviving_pane(&mux, &saved, false).is_none());
    let remote = record(r#"{"remote":{"hostId":"ssh"}}"#);
    assert!(surviving_pane(&mux, &remote, false).is_none());
    assert!(surviving_pane(&remote, &Object::default(), false).is_none());
    let config = reboot(&saved);
    assert_eq!(
        config,
        record(r#"{"lastActivityAt":31,"id":"old","workingDir":"/ws"}"#)
    );
}
