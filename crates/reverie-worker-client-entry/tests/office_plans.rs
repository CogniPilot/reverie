use serde_json::Value;
use std::process::Command;

const ENTRY: &str = env!("CARGO_BIN_EXE_reverie-worker-client-entry");

#[test]
fn plans_help_runs_in_the_native_entry_without_a_worker_credential() {
    for args in [&["plans", "--help"][..], &["office", "plans", "--help"]] {
        let output = Command::new(ENTRY).env_clear().args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains("Read usage and resets"));
        assert!(help.contains("show"));
    }
}

#[test]
fn the_worker_entry_does_not_use_a_human_session() {
    let output = Command::new(ENTRY)
        .env_clear()
        .env("REVERIE_API_URL", "http://127.0.0.1:1")
        .args(["plans", "--session-stdin", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let body: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body["success"], false);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("installed laptop identity")
    );
}
