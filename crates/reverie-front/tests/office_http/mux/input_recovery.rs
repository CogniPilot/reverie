use super::{
    Fixture, INVITED, PASSWORD, PrivateTmux, Running, account, cli_reply, owner_cli,
    register_terminal, send_input, terminal_office, wait_for_raw_text,
};
use reverie_contracts::terminal_api::input_fingerprint;
use reverie_store::terminal_receipts::{Admission, Tag, reserve};
use serde_json::json;

const HOLD: &str = "/api/sessions/fixture-tab/input-hold";
const OLD_TEXT: &str = "uncertain draft fixture";
const OLD_REQUEST: &str =
    r#"{"input":"uncertain draft fixture","clientId":"recovery-fixture","seq":17,"useMux":false}"#;

#[tokio::test]
async fn owner_releases_the_exact_hold_without_replaying_after_restart() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    data.write(
        "state.json",
        json!({"sessions":{"fixture-tab":{"id":"fixture-tab","mode":"shell"}}}),
    );
    register_terminal(&data, tmux.pid());
    let operation = pending_operation(&data);
    let buffer = format!("reverie-{operation}");
    tmux.execute(&["set-buffer", "-b", &buffer, OLD_TEXT]);
    tmux.execute(&["set-buffer", "-b", "unrelated-fixture", "unrelated"]);

    let running = terminal_office(&data).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let headers = [
        ("cookie", owner.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    let request = json!({"operationId":operation}).to_string();
    assert_recovery_admission(&running, &headers, &guest, &request).await;
    let current = running.call("GET", HOLD, "", &headers).await;
    assert_eq!(
        current.json["data"],
        json!({"state":"held","operationId":operation})
    );
    assert_eq!(current.headers["cache-control"], "no-store");
    assert_eq!(send_input(&running, OLD_REQUEST).await.status, 409);
    assert_released(&running, &owner, &headers, &operation, &request).await;
    assert_eq!(
        tmux.execute(&["list-buffers", "-F", "#{buffer_name}"])
            .trim(),
        "unrelated-fixture"
    );
    running.stop().await;

    let restarted = terminal_office(&data).await;
    let owner = restarted.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", restarted.authority);
    let headers = [
        ("cookie", owner.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    let retried = restarted.call("POST", HOLD, &request, &headers).await;
    assert_eq!(retried.json["data"]["state"], "released");
    assert_eq!(send_input(&restarted, OLD_REQUEST).await.status, 409);
    let fresh = OLD_REQUEST
        .replace("17", "18")
        .replace(OLD_TEXT, "new raw fixture");
    assert_eq!(send_input(&restarted, &fresh).await.status, 200);
    let screen = wait_for_raw_text(&tmux, "new raw fixture").await;
    assert!(!screen.contains(OLD_TEXT));
    restarted.stop().await;
}

fn pending_operation(data: &Fixture) -> String {
    let units: Vec<_> = OLD_TEXT.encode_utf16().collect();
    let tag = Tag {
        client_id: "recovery-fixture".into(),
        seq: 17,
        fingerprint: input_fingerprint(&units, None, Some(false), false, false),
    };
    let Admission::Reserved(pending) =
        reserve(&data.0, "fixture-tab", tag, "e".repeat(64)).unwrap()
    else {
        panic!("Fixture input must be reserved");
    };
    pending.operation_id().unwrap().to_owned()
}

async fn assert_recovery_admission(
    running: &Running,
    owner: &[(&str, &str)],
    guest: &str,
    request: &str,
) {
    assert_eq!(
        running
            .call("POST", HOLD, request, &owner[..1])
            .await
            .status,
        403
    );
    let guest = [("cookie", guest), owner[1], owner[2]];
    assert_eq!(running.call("GET", HOLD, "", &guest).await.status, 403);
    assert_eq!(
        running.call("POST", HOLD, request, &guest).await.status,
        403
    );
    let stale = json!({"operationId":"f".repeat(32)}).to_string();
    assert_eq!(running.call("POST", HOLD, &stale, owner).await.status, 409);
}

async fn assert_released(
    running: &Running,
    cookie: &str,
    headers: &[(&str, &str)],
    operation: &str,
    request: &str,
) {
    let reply = if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        let hold =
            cli_reply(owner_cli(running, cookie, &["input-hold", "fixture-tab"]).await).await;
        assert_eq!(hold["data"]["operationId"], operation);
        cli_reply(
            owner_cli(
                running,
                cookie,
                &["release-input", "fixture-tab", "--operation-id", operation],
            )
            .await,
        )
        .await
    } else {
        running.call("POST", HOLD, request, headers).await.json
    };
    assert_eq!(
        reply["data"],
        json!({"state":"released","operationId":operation}),
        "{reply}"
    );
}
