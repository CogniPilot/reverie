use super::*;
use crate::plan_install_receipt::Provider;
use serde_json::{Value, json};

#[test]
fn stock_screens_keep_the_current_url_code_and_exit_evidence() {
    let screen = parse_screen(
        Provider::Openai,
        concat!(
            "https://example.test/docs\n",
            "\x1b[1mhttps://auth.openai.com/codex/device\x1b[0m\n    AB12-CD345\n"
        ),
        None,
    );
    assert_eq!(
        serde_json::to_value(screen).unwrap(),
        json!({
            "url": "https://auth.openai.com/codex/device", "code":"AB12-CD345",
            "needsCode": false, "exitCode": null, "error": null,
        })
    );
    let screen = parse_screen(
        Provider::Anthropic,
        concat!(
            "https://claude.com/cai/oauth/authorize?code=true\n",
            "Paste code here if prompted > OAuth error: Invalid code\n",
        ),
        Some(9),
    );
    assert_eq!(
        serde_json::to_value(screen).unwrap(),
        json!({
            "url": "https://claude.com/cai/oauth/authorize?code=true", "code":null,
            "needsCode": false, "exitCode": 9, "error": "OAuth error: Invalid code",
        })
    );
}

fn decision(exit: Option<u32>, credentials: bool, status: Value, now: u32) -> Value {
    let input = Inputs {
        screen: parse_screen(Provider::Anthropic, "", exit),
        credentials_changed: credentials,
        status: if status.is_null() {
            None
        } else {
            Some(serde_json::from_value(status).unwrap())
        },
        now: u64::from(now),
        deadline: 50,
    };
    let mut snapshot = Snapshot::starting();
    snapshot.update(input);
    serde_json::to_value(snapshot).unwrap()
}

#[test]
fn a_known_login_requires_new_credentials_or_successful_cli_exit() {
    let logged_in = json!({"loggedIn":true,"who":"synthetic@example.invalid"});
    assert_eq!(
        decision(None, false, logged_in.clone(), 0)["state"],
        "starting"
    );
    assert_eq!(
        decision(None, true, logged_in.clone(), 99)["state"],
        "signed_in"
    );
    assert_eq!(
        decision(Some(0), false, logged_in, 0)["message"],
        "Signed in as synthetic@example.invalid"
    );
    assert_eq!(
        decision(Some(0), false, Value::Null, 0)["state"],
        "verifying"
    );
    assert_eq!(decision(None, false, Value::Null, 50)["state"], "timeout");
}

#[test]
fn provider_output_cannot_supply_an_exit_receipt() {
    let screen = parse_screen(Provider::Openai, "__REVERIE_LOGIN_EXIT=0", None);
    assert!(serde_json::to_value(screen).unwrap()["exitCode"].is_null());
}

#[test]
fn refuses_non_literal_codes_and_preserves_terminal_cancellation() {
    assert_eq!(
        authorization_code(" \u{feff}AB12#Cd34=\r\n"),
        Some("AB12#Cd34=")
    );
    for invalid in ["a", "AB12\nCD34", "AB12\0CD34", "AB12éCD34", "AB12 CD34"] {
        assert_eq!(authorization_code(invalid), None);
    }
    let input = Inputs {
        screen: parse_screen(Provider::Openai, "", Some(0)),
        credentials_changed: true,
        status: Some(Status {
            logged_in: true,
            who: None,
        }),
        now: 0,
        deadline: 50,
    };
    let mut cancelled = Snapshot::starting();
    cancelled.cancel();
    cancelled.update(input);
    assert!(cancelled.state.terminal());
    assert_eq!(
        serde_json::to_value(cancelled).unwrap()["state"],
        "cancelled"
    );
}

#[test]
fn provider_cli_startup_errors_and_signed_out_exit_are_failures() {
    for exit in [126, 127] {
        let result = decision(Some(exit), false, Value::Null, 0);
        assert_eq!(result["state"], "failed");
        assert!(
            result["message"]
                .as_str()
                .unwrap()
                .contains("CLI is missing or not executable")
        );
    }
    assert_eq!(
        decision(Some(0), false, json!({"loggedIn":false}), 0)["state"],
        "failed"
    );
}

#[test]
fn timeout_cannot_be_changed_by_later_credentials() {
    let mut snapshot = Snapshot::starting();
    snapshot.update(Inputs {
        screen: parse_screen(Provider::Openai, "", None),
        credentials_changed: false,
        status: None,
        now: 50,
        deadline: 50,
    });
    assert_eq!(snapshot.state, State::Timeout);
    snapshot.update(Inputs {
        screen: parse_screen(Provider::Openai, "", Some(0)),
        credentials_changed: true,
        status: Some(Status {
            logged_in: true,
            who: None,
        }),
        now: 51,
        deadline: 50,
    });
    assert_eq!(snapshot.state, State::Timeout);
}
