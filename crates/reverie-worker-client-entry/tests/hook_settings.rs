use reverie_office_cli::boxed_claude_settings;
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn installed_worker_prints_the_same_fixed_settings_without_a_credential() {
    let entry = env!("CARGO_BIN_EXE_reverie-worker-client-entry");
    let output = Command::new(entry)
        .args(["worker-client", "hook-settings"])
        .env_clear()
        .output()
        .unwrap();
    assert!(output.status.success());
    let settings: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        settings,
        serde_json::to_value(boxed_claude_settings()).unwrap()
    );
    let session_start = &settings["hooks"]["SessionStart"];
    assert_eq!(session_start.as_array().unwrap().len(), 4);
    assert_eq!(
        session_start[0]["matcher"],
        json!("startup|resume|clear|fork")
    );
    assert_eq!(session_start[1]["matcher"], json!("compact"));
    assert_eq!(
        session_start[0]["hooks"][0]["command"],
        json!("/opt/reverie-worker-client/bin/reverie worker-callback session-brief")
    );
    assert_eq!(
        session_start[1]["hooks"][0]["command"],
        json!(
            "/opt/reverie-worker-client/bin/reverie worker-callback hook-event --event compact_finished"
        )
    );
    assert_eq!(
        session_start[2]["hooks"][0]["command"],
        json!("/opt/reverie-worker-client/bin/reverie worker-callback chat-context SessionStart")
    );
    let wake = &session_start[3]["hooks"][0];
    assert_eq!(wake["asyncRewake"], json!(true));
    assert_eq!(
        wake["command"],
        json!("/opt/reverie-worker-client/bin/reverie worker-callback chat-wake")
    );
    assert_eq!(settings["hooks"]["Stop"][1]["hooks"][0], *wake);
    assert_eq!(
        settings["hooks"]["UserPromptSubmit"][1]["hooks"][0]["command"],
        json!(
            "/opt/reverie-worker-client/bin/reverie worker-callback chat-context UserPromptSubmit"
        )
    );
}
