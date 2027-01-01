use super::{Fixture, INVITED, PASSWORD, Running, account};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use serde_json::json;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command as AsyncCommand},
    time::timeout,
};

#[path = "mux/composer_submit.rs"]
mod composer_submit;
#[path = "mux/direct_room.rs"]
mod direct_room;
#[path = "mux/input_recovery.rs"]
mod input_recovery;
#[path = "mux/provider_events.rs"]
mod provider_events;
#[path = "mux/room_seats.rs"]
mod room_seats;
#[path = "mux/session_list.rs"]
mod session_list;
#[path = "mux/shell_launch.rs"]
mod shell_launch;
#[path = "mux/wait_output.rs"]
mod wait_output;

const INVENTORY: &str = "/api/mux-sessions";
const STREAM: &str = "/api/sessions/fixture-tab/terminal/stream";
const HOLDS: &str = "/api/sessions/fixture-tab/provider-hold";
const RESIZE: &str = "/api/sessions/fixture-tab/resize";
const INPUT: &str = "/api/sessions/fixture-tab/input";

#[tokio::test]
async fn standalone_input_receipts_survive_an_office_restart() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        "state.json",
        json!({"sessions":{"fixture-tab":{"id":"fixture-tab","mode":"shell"}}}),
    );
    register_terminal(&data, tmux.pid());
    let command = r#"{"input":"local raw fixture","clientId":"example","seq":7,"useMux":false}"#;
    let running = terminal_office(&data).await;
    let reply = send_input(&running, command).await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    assert_eq!(reply.json["data"]["duplicate"], false);
    let fingerprint = reply.json["data"]["receipt"]["fingerprint"]
        .as_str()
        .unwrap();
    let path = format!(
        "/api/sessions/fixture-tab/input-receipt?clientId=example&seq=7&fingerprint={fingerprint}"
    );
    let text = wait_for_raw_text(&tmux, "local raw fixture").await;
    let duplicate = send_input(&running, command).await;
    assert_eq!(duplicate.json["data"]["duplicate"], true);
    let changed = command.replace("local raw fixture", "different input");
    assert_eq!(send_input(&running, &changed).await.status, 409);
    running.stop().await;

    let restarted = terminal_office(&data).await;
    let cookie = restarted.login("owner", PASSWORD).await.cookie();
    let receipt = restarted
        .call("GET", &path, "", &[("cookie", &cookie)])
        .await;
    assert_eq!(receipt.json["data"]["state"], "confirmed");
    assert_eq!(receipt.headers["cache-control"], "no-store");
    let duplicate = send_input(&restarted, command).await;
    assert_eq!(
        duplicate.json["data"]["duplicate"], true,
        "{}",
        duplicate.json
    );
    assert_eq!(
        tmux.execute(&["capture-pane", "-p", "-t", "reverie-ac"]),
        text
    );
    if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        assert_cli_sends_and_reads_a_receipt(&restarted, &cookie, &tmux).await;
    }

    tmux.execute(&["respawn-pane", "-k", "-t", "reverie-ac", "cat"]);
    register_terminal(&data, tmux.pid());
    let receipt = restarted
        .call("GET", &path, "", &[("cookie", &cookie)])
        .await;
    assert_eq!(receipt.json["data"]["state"], "held");
    assert_eq!(send_input(&restarted, command).await.status, 409);
    assert!(
        !tmux
            .execute(&["capture-pane", "-p", "-t", "reverie-ac"])
            .contains("local raw fixture")
    );
    restarted.stop().await;
}

async fn send_input(running: &Running, body: &str) -> super::Reply {
    let owner = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    running
        .call(
            "POST",
            INPUT,
            body,
            &[
                ("cookie", &owner),
                ("origin", &origin),
                ("content-type", "application/json"),
            ],
        )
        .await
}

async fn assert_cli_sends_and_reads_a_receipt(running: &Running, cookie: &str, tmux: &PrivateTmux) {
    let text = "compiled CLI fixture";
    let sent =
        cli_reply(owner_cli(running, cookie, &["send", "fixture-tab", "--text", text]).await).await;
    assert_eq!(sent["data"]["duplicate"], false, "{sent}");
    let request_id = sent["data"]["receipt"]["clientId"].as_str().unwrap();
    let receipt = cli_reply(
        owner_cli(
            running,
            cookie,
            &[
                "receipt",
                "fixture-tab",
                "--text",
                text,
                "--request-id",
                request_id,
            ],
        )
        .await,
    )
    .await;
    assert_eq!(receipt["data"], sent["data"]["receipt"]);
    assert_eq!(receipt["data"]["state"], "confirmed");
    let screen = wait_for_raw_text(tmux, text).await;
    assert_eq!(screen.matches(text).count(), 1);
}

async fn wait_for_raw_text(tmux: &PrivateTmux, text: &str) -> String {
    timeout(Duration::from_secs(3), async {
        loop {
            let screen = tmux.execute(&["capture-pane", "-p", "-t", "reverie-ac"]);
            if screen.contains(text) {
                return screen;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("raw input should reach the private pane")
}

#[tokio::test]
async fn standalone_resizes_only_the_registered_owner_pane() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        "state.json",
        json!({"sessions":{"fixture-tab":{"id":"fixture-tab"}}}),
    );
    register_terminal(&data, tmux.pid());
    let running = terminal_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let owner = [
        ("cookie", cookie.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    let request = r#"{"cols":109,"rows":21,"viewportType":"mobile"}"#;
    assert_eq!(
        running
            .call("POST", RESIZE, request, &owner[..1])
            .await
            .status,
        403
    );
    let invalid = running
        .call("POST", RESIZE, r#"{"cols":501,"rows":21}"#, &owner)
        .await;
    assert_eq!(invalid.status, 400);
    let result = running.call("POST", RESIZE, request, &owner).await;
    assert_eq!(result.status, 200, "{}", result.json);
    assert_eq!(result.json, json!({"cols":109,"rows":21}));
    if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        let cli = owner_cli(
            &running,
            &cookie,
            &["resize", "fixture-tab", "--cols", "93", "--rows", "17"],
        )
        .await;
        assert_eq!(cli_reply(cli).await, json!({"cols":93,"rows":17}));
    }
    tmux.execute(&["respawn-pane", "-k", "-t", "reverie-ac", "cat"]);
    assert_eq!(
        running.call("POST", RESIZE, request, &owner).await.status,
        409
    );
    running.stop().await;
}

#[tokio::test]
async fn owner_reconciles_only_the_confirmed_live_local_pane() {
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
    let saved =
        json!({"sessions":{"fixture-tab":{"id":"fixture-tab","providerDispatchHeld":true}}});
    data.write("state.json", saved.clone());
    register_terminal(&data, tmux.pid());
    let running = terminal_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let owner_headers = [
        ("cookie", cookie.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    assert_reconciliation_admission(&running, &owner_headers, &guest).await;
    let input = r#"{"input":"checked input","clientId":"checked","seq":1,"useMux":false}"#;
    assert_terminal_input_admission(&running, &owner_headers, &guest, input).await;
    assert!(
        !tmux
            .execute(&["capture-pane", "-p", "-t", "reverie-ac"])
            .contains("checked input")
    );

    let claim = r#"{"observation":"running"}"#;
    let auto = running
        .call("POST", HOLDS, r#"{"observation":"auto"}"#, &owner_headers)
        .await;
    assert_eq!(auto.json["data"]["outcome"], "held");
    assert_eq!(auto.json["data"]["reason"], "provider-not-visible");
    let accepted = running.call("POST", HOLDS, claim, &owner_headers).await;
    assert_eq!(accepted.status, 200, "{}", accepted.json);
    assert_eq!(accepted.json["data"]["launchHeld"], true);
    assert_eq!(accepted.json["data"]["presence"], "owner");
    assert_eq!(accepted.json["data"]["source"], "owner");
    assert_eq!(accepted.json["data"]["inputHeld"], false);
    assert_eq!(accepted.json["data"]["statusSource"], "live");
    let applied = running.call("POST", INPUT, input, &owner_headers).await;
    assert_eq!(applied.status, 200, "{}", applied.json);
    let _ = wait_for_raw_text(&tmux, "checked input").await;
    let status = running.call("GET", HOLDS, "", &owner_headers).await;
    assert_eq!(status.json["data"]["inputHeld"], false);
    assert_eq!(
        status.json["data"]["lastReconciliation"]["outcome"],
        "confirmed"
    );

    assert_read_revokes_original_provider_presence(&data, &running, &tmux, &owner_headers).await;
    assert_cli_withdraws_provider_presence(&running, &cookie, &owner_headers).await;
    assert_eq!(
        std::fs::read_to_string(data.0.join("state.json")).unwrap(),
        saved.to_string()
    );

    tmux.execute(&["respawn-pane", "-k", "-t", "reverie-ac", "cat"]);
    let stale = running.call("GET", HOLDS, "", &owner_headers).await;
    assert_eq!(stale.json["data"]["inputHeld"], true);
    assert!(stale.json["data"]["presence"].is_null());
    register_terminal(&data, tmux.pid());
    let rebound = running.call("GET", HOLDS, "", &owner_headers).await;
    assert_eq!(rebound.json["data"]["inputHeld"], true);
    assert!(rebound.json["data"]["presence"].is_null());
    running.stop().await;
}

async fn assert_read_revokes_original_provider_presence(
    data: &Fixture,
    running: &Running,
    tmux: &PrivateTmux,
    owner: &[(&str, &str)],
) {
    let terminal = "/api/sessions/fixture-tab/terminal";
    let original = tmux.pid();
    let mut stream = open_stream(running, owner[0].1).await;
    register_terminal(data, i32::MAX);
    assert_eq!(running.call("GET", terminal, "", owner).await.status, 409);
    register_terminal(data, original);
    assert_eq!(running.call("GET", terminal, "", owner).await.status, 200);
    tmux.execute(&["send-keys", "-t", "reverie-ac", "-l", "new observation"]);
    timeout(Duration::from_secs(4), async {
        while let Some(frame) = next_stream_frame(&mut stream).await {
            assert!(!frame.contains("new observation"));
        }
    })
    .await
    .expect("The stream's old registration must close");
    let status = running.call("GET", HOLDS, "", owner).await;
    assert_eq!(status.json["data"]["inputHeld"], true, "{}", status.json);
    assert!(status.json["data"]["presence"].is_null());
    let repair = running
        .call("POST", HOLDS, r#"{"observation":"running"}"#, owner)
        .await;
    assert_eq!(repair.json["data"]["presence"], "owner", "{}", repair.json);
}

async fn assert_terminal_input_admission(
    running: &Running,
    owner_headers: &[(&str, &str)],
    guest: &str,
    input: &str,
) {
    let [cookie, origin, _] = owner_headers else {
        panic!("owner, origin and JSON headers")
    };
    let missing_origin = running.call("POST", INPUT, input, &[*cookie]).await;
    assert_eq!(missing_origin.status, 403);
    let guest_headers = [("cookie", guest), *origin];
    let guest = running.call("POST", INPUT, input, &guest_headers).await;
    assert_eq!(guest.status, 403);
    let composer = input.replace(r#""useMux":false"#, r#""useMux":true"#);
    let unsupported = running.call("POST", INPUT, &composer, owner_headers).await;
    assert_eq!(unsupported.status, 409);
    let refused = running.call("POST", INPUT, input, owner_headers).await;
    assert_eq!(refused.status, 409);
    assert!(refused.json.to_string().contains("Nothing was typed"));
}

async fn assert_reconciliation_admission(
    running: &Running,
    owner_headers: &[(&str, &str)],
    guest: &str,
) {
    let [cookie, origin, _] = owner_headers else {
        panic!("owner, origin and JSON headers")
    };
    let claim = r#"{"observation":"running"}"#;
    assert_eq!(
        running.call("POST", HOLDS, claim, &[*cookie]).await.status,
        403
    );
    let guest_headers = [("cookie", guest), *origin];
    assert_eq!(
        running
            .call("POST", HOLDS, claim, &guest_headers)
            .await
            .status,
        403
    );
    let invalid = r#"{"observation":"running","pid":1}"#;
    assert_eq!(
        running
            .call("POST", HOLDS, invalid, owner_headers)
            .await
            .status,
        400
    );
}

async fn assert_cli_withdraws_provider_presence(
    running: &Running,
    cookie: &str,
    owner_headers: &[(&str, &str)],
) {
    if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        let withdraw = owner_cli(
            running,
            cookie,
            &["reconcile", "fixture-tab", "--observation", "not-running"],
        )
        .await;
        let reply = cli_reply(withdraw).await;
        assert_eq!(reply["data"]["outcome"], "not-running");
        assert_eq!(reply["data"]["inputHeld"], true);
        assert_eq!(reply["data"]["launchHeld"], true);
        let claim = r#"{"observation":"running"}"#;
        assert_eq!(
            running.call("POST", HOLDS, claim, owner_headers).await.json["data"]["presence"],
            "owner"
        );
    }
}

#[tokio::test]
async fn standalone_reports_saved_terminal_holds_only_to_the_owner() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let mut state = json!({
        "sessions": {"fixture-tab": {"id":"fixture-tab","terminalInputHeld":true,"token":"private-state-fixture"}},
        "__providerLaunchIntentsV1": {"version":1,"kind":"observed","rows":{
            "fixture-tab":{"version":1,"phase":"dispatch-intent","sessionId":"fixture-tab",
                "attemptId":"12121212-1212-1212-1212-121212121212","mode":"codex","owner":null,
                "transport":"local-mux","configurationDigest":"a".repeat(64)}
        }}
    });
    data.write("state.json", state.clone());
    let saved = state.to_string().replacen(
        r#""sessions":{"#,
        r#""sessions":{"\ud800":{"id":"\ud800"},"#,
        1,
    );
    std::fs::write(data.0.join("state.json"), saved).unwrap();
    data.write(
        "owner-stops/fixture-tab.json",
        json!({"fence":"a".repeat(32),"notAfter":1}),
    );
    let first = Running::start(&data.0).await;
    let owner = first.login("owner", PASSWORD).await.cookie();
    let guest = first.login("invited", PASSWORD).await.cookie();
    assert_eq!(first.call("GET", HOLDS, "", &[]).await.status, 401);
    assert_eq!(
        first
            .call("GET", HOLDS, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );

    let reply = first.call("GET", HOLDS, "", &[("cookie", &owner)]).await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.headers["cache-control"], "no-store");
    let hold = reply.json["data"].clone();
    assert_eq!(hold["statusSource"], "saved");
    assert_eq!(hold["holdKind"], "loaded-intent");
    assert_eq!(hold["ownerStopPending"], true);
    assert_eq!(hold["terminalInputHeld"], true);
    assert_eq!(hold["inputHeld"], true);
    assert!(hold["reconcile"].is_null());
    assert!(!hold.to_string().contains("private-state-fixture"));
    if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        let status = cli_reply(owner_cli(&first, &owner, &["status", "fixture-tab"]).await).await;
        assert_eq!(status["version"], 1);
        assert_eq!(status["data"], hold);
    }
    first.stop().await;

    state["__providerLaunchIntentsV1"] = json!(null);
    data.write("state.json", state.clone());
    let restarted = Running::start(&data.0).await;
    let owner = restarted.login("owner", PASSWORD).await.cookie();
    let status = restarted
        .call("GET", HOLDS, "", &[("cookie", &owner)])
        .await;
    assert_eq!(status.json["data"], hold);
    state["sessions"]["fixture-tab"]["providerDispatchHeld"] = json!(true);
    state
        .as_object_mut()
        .unwrap()
        .remove("__providerLaunchIntentsV1");
    data.write("state.json", state);
    let status = restarted
        .call("GET", HOLDS, "", &[("cookie", &owner)])
        .await;
    assert_eq!(status.json["data"]["holdKind"], "intrinsic");
    std::fs::remove_file(data.0.join("owner-stops/fixture-tab.json")).unwrap();
    data.write(
        "state.json",
        json!({"sessions":{"fixture-tab":{"id":"fixture-tab"}}}),
    );
    let status = restarted
        .call("GET", HOLDS, "", &[("cookie", &owner)])
        .await;
    assert_eq!(status.json["data"]["launchHeld"], false);
    assert_eq!(status.json["data"]["ownerStopPending"], false);
    assert_eq!(status.json["data"]["terminalInputHeld"], false);
    data.write(
        "state.json",
        json!({"sessions":{"fixture-tab":{"id":"different-tab"}}}),
    );
    let rebound = restarted
        .call("GET", HOLDS, "", &[("cookie", &owner)])
        .await;
    assert_eq!(rebound.status, 503);
    restarted.stop().await;
}

#[tokio::test]
async fn standalone_loads_existing_terminal_inventory_for_the_owner() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let original = json!([
        {"sessionId":"restored-a","muxName":"reverie-a","pid":10,"discovered":true},
        {"sessionId":"saved-a","muxName":"reverie-a","pid":11,"workingDir":"/workspace",
          "remote":{"host":"synthetic.test","owned":false},"tmuxSocket":"old",
          "dockerPaneKey":"a".repeat(32)},
        {"sessionId":"restored-b","muxName":"reverie-b","pid":12,"discovered":true}
    ]);
    data.write("mux-sessions.json", original.clone());
    let isolated = [
        ("TMUX_TMPDIR", data.0.as_os_str()),
        ("REVERIE_TMUX_SOCKET", OsStr::new("mux-restore")),
    ];
    let running = Running::with_env(&data.0, false, &isolated).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();

    assert_eq!(running.call("GET", INVENTORY, "", &[]).await.status, 401);
    assert_eq!(
        running
            .call("GET", INVENTORY, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    let mixed = [
        ("cookie", owner.as_str()),
        ("x-reverie-parent-session", "fixture"),
    ];
    assert_eq!(running.call("GET", INVENTORY, "", &mixed).await.status, 403);
    let reply = running
        .call("GET", INVENTORY, "", &[("cookie", &owner)])
        .await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    assert_eq!(reply.headers["cache-control"], "no-store");
    assert!(reply.json["muxAvailable"].is_boolean());
    assert_eq!(
        reply.json["sessions"],
        json!([
            {"sessionId":"saved-a","muxName":"reverie-a","pid":11,"workingDir":"/workspace",
              "remote":{"host":"synthetic.test","owned":false}},
            {"sessionId":"restored-b","muxName":"reverie-b","pid":12,"discovered":true}
        ])
    );
    let saved = std::fs::read_to_string(data.0.join("mux-sessions.json")).unwrap();
    assert_eq!(saved, original.to_string());
    running.stop().await;

    let restarted = Running::with_env(&data.0, false, &isolated).await;
    let owner = restarted.login("owner", PASSWORD).await.cookie();
    let restored = restarted
        .call("GET", INVENTORY, "", &[("cookie", &owner)])
        .await;
    assert_eq!(restored.status, 200);
    assert_eq!(restored.json["sessions"], reply.json["sessions"]);
    restarted.stop().await;
}

struct PrivateTmux(PathBuf);

impl PrivateTmux {
    fn client(&self) -> Command {
        let mut command = Command::new("tmux");
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("TMUX_TMPDIR", &self.0)
            .args(["-f", "/dev/null", "-L", "mux-stats"]);
        command
    }

    fn start(path: &Path) -> Option<Self> {
        Self::start_with(path, &["cat"])
    }

    fn start_with(path: &Path, command: &[&str]) -> Option<Self> {
        for (tool, arg) in [("tmux", "-V"), ("ps", "--version")] {
            let result = Command::new(tool)
                .arg(arg)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            match result {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
                result => assert!(result.unwrap().success(), "{tool} probe failed"),
            }
        }
        let tmux = Self(path.into());
        assert!(
            tmux.client()
                .args([
                    "new-session",
                    "-d",
                    "-x",
                    "80",
                    "-y",
                    "8",
                    "-s",
                    "reverie-ac"
                ])
                .args(command)
                .status()
                .unwrap()
                .success()
        );
        Some(tmux)
    }

    fn pid(&self) -> i32 {
        let output = self
            .client()
            .args(["display-message", "-p", "-t", "reverie-ac", "#{pane_pid}"])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn execute(&self, args: &[&str]) -> String {
        let result = self.client().args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    }

    fn type_line(&self, target: &str, text: &str) {
        self.execute(&["send-keys", "-t", target, "-l", text]);
        self.execute(&["send-keys", "-t", target, "Enter"]);
    }
}

fn register_terminal(data: &Fixture, pid: i32) {
    data.write(
        "mux-sessions.json",
        json!([{"sessionId":"fixture-tab", "muxName":"reverie-ac", "pid":pid}]),
    );
}

async fn open_stream(running: &Running, cookie: &str) -> Incoming {
    let (response, _connection) = tokio::time::timeout(
        Duration::from_secs(6),
        running.request("GET", STREAM, b"", &[("cookie", cookie)]),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let mut body = response.into_body();
    assert_eq!(
        next_stream_frame(&mut body).await.as_deref(),
        Some("event: ready\ndata: {}\n\n")
    );
    body
}

async fn next_stream_frame(body: &mut Incoming) -> Option<String> {
    body.frame()
        .await
        .map(|frame| String::from_utf8(frame.unwrap().into_data().unwrap().to_vec()).unwrap())
}

async fn owner_cli(running: &Running, cookie: &str, args: &[&str]) -> Child {
    let executable = std::env::var_os("REVERIE_TEST_BACKEND").expect("use the built native CLI");
    let mut child = AsyncCommand::new(executable)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("REVERIE_API_URL", format!("http://{}", running.authority))
        .args(["--office", "terminal"])
        .args(args)
        .args(["--session-stdin", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(cookie.as_bytes())
        .await
        .unwrap();
    child
}

async fn cli_reply(child: Child) -> serde_json::Value {
    let reply = timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(reply.status.success(), "{reply:?}");
    serde_json::from_slice(&reply.stdout).unwrap()
}

async fn cli_event(output: &mut (impl AsyncBufReadExt + Unpin)) -> serde_json::Value {
    let mut line = String::new();
    let bytes = timeout(Duration::from_secs(10), output.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert!(bytes > 0);
    serde_json::from_str(&line).unwrap()
}

#[tokio::test]
#[ignore = "requires REVERIE_TEST_BACKEND pointing to the built native CLI"]
async fn native_cli_lists_reads_and_follows_a_real_office_terminal() {
    let data = Fixture::new();
    let tmux = PrivateTmux::start(&data.0).expect("tmux in the native development environment");
    data.write("owner-auth.json", account("owner", 1));
    register_terminal(&data, tmux.pid());
    let running = terminal_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let list = cli_reply(owner_cli(&running, &cookie, &["list"]).await).await;
    assert_eq!(list["data"]["sessions"][0]["sessionId"], "fixture-tab");

    tmux.type_line("reverie-ac", "before-follow");
    let snapshot = cli_reply(owner_cli(&running, &cookie, &["show", "fixture-tab"]).await).await;
    assert!(
        snapshot["data"]["terminalBuffer"]
            .as_str()
            .unwrap()
            .contains("before-follow")
    );

    let mut follow = owner_cli(&running, &cookie, &["watch", "fixture-tab"]).await;
    let mut output = BufReader::new(follow.stdout.take().unwrap());
    assert_eq!(cli_event(&mut output).await["event"], "ready");
    tmux.type_line("reverie-ac", "after-follow🙂");
    let event = cli_event(&mut output).await;
    assert_eq!(event["event"], "output");
    assert!(event["data"].as_str().unwrap().contains("after-follow🙂"));

    let origin = format!("http://{}", running.authority);
    let logout = running
        .call(
            "POST",
            "/api/owner/logout",
            "",
            &[("cookie", &cookie), ("origin", &origin)],
        )
        .await;
    assert_eq!(logout.status, 200);
    timeout(Duration::from_secs(10), async {
        while cli_event(&mut output).await["event"] != "closed" {}
    })
    .await
    .unwrap();
    assert!(follow.wait().await.unwrap().success());
    running.stop().await;
}

#[tokio::test]
async fn standalone_streams_one_pane_without_changing_geometry_and_stops_on_logout() {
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
    register_terminal(&data, tmux.pid());
    let pane = tmux.execute(&["display-message", "-p", "-t", "reverie-ac", "#{pane_id}"]);
    let other = tmux.execute(&[
        "new-window",
        "-dP",
        "-F",
        "#{pane_id}",
        "-t",
        "reverie-ac",
        "cat",
    ]);
    let running = terminal_office(&data).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    assert_eq!(running.call("GET", STREAM, "", &[]).await.status, 401);
    assert_eq!(
        running
            .call("GET", STREAM, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );

    let geometry = [
        "display-message",
        "-p",
        "-t",
        pane.trim(),
        "#{pane_width}x#{pane_height}",
    ];
    let original = tmux.execute(&geometry);
    let mut stream = open_stream(&running, &owner).await;
    assert_eq!(tmux.execute(&geometry), original);
    tmux.type_line(other.trim(), "other-pane-secret");
    tmux.type_line(pane.trim(), "live🙂-confirmed");
    tokio::time::timeout(Duration::from_secs(6), async {
        let mut output = String::new();
        while !output.contains("live🙂-confirmed") {
            output.push_str(&next_stream_frame(&mut stream).await.unwrap());
        }
        assert!(!output.contains("other-pane-secret"));
    })
    .await
    .unwrap();

    let origin = format!("http://{}", running.authority);
    let revoked = running
        .call(
            "POST",
            "/api/owner/logout",
            "",
            &[("origin", &origin), ("cookie", &owner)],
        )
        .await;
    assert_eq!(revoked.status, 200);
    tokio::time::timeout(Duration::from_secs(7), async {
        while next_stream_frame(&mut stream).await.is_some() {}
    })
    .await
    .unwrap();
    assert_eq!(tmux.execute(&geometry), original);
    running.stop().await;
}

#[tokio::test]
async fn standalone_stream_closes_before_yielding_replacement_pane_output() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    data.write("owner-auth.json", account("owner", 1));
    let pid = tmux.pid();
    register_terminal(&data, pid);
    let running = terminal_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let mut stream = open_stream(&running, &cookie).await;

    tmux.execute(&["respawn-pane", "-k", "-t", "reverie-ac", "cat"]);
    assert_ne!(tmux.pid(), pid);
    tmux.type_line("reverie-ac", "replacement-private");
    tokio::time::timeout(Duration::from_secs(7), async {
        while let Some(event) = next_stream_frame(&mut stream).await {
            assert!(!event.contains("replacement-private"));
        }
    })
    .await
    .unwrap();
    assert_eq!(
        running
            .call("GET", STREAM, "", &[("cookie", &cookie)])
            .await
            .status,
        409
    );
    running.stop().await;
}

#[tokio::test]
async fn standalone_serves_confirmed_pane_history_with_the_existing_response_fields() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start_with(
        &data.0,
        &[
            "sh",
            "-c",
            "printf 'old row\\nrow1\\nrow2\\nrow3\\nrow4\\nrow5\\nrow6\\nrow7\\nrow8\\nrow9\\nready🙂\\n'; exec cat",
        ],
    ) else {
        return;
    };
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        "mux-sessions.json",
        json!([
            {"sessionId":"fixture-tab", "muxName":"reverie-ac", "pid":tmux.pid()}
        ]),
    );
    let running = terminal_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let auth = [("cookie", cookie.as_str())];
    let path = "/api/sessions/fixture-tab/terminal";
    let visible = tokio::time::timeout(
        Duration::from_secs(3),
        read_ready_terminal(&running, path, &auth),
    )
    .await
    .unwrap();
    assert_eq!(visible.json["success"], true);
    assert_eq!(visible.headers["cache-control"], "no-store");
    let timing = visible.headers["server-timing"].to_str().unwrap();
    for metric in ["capture;dur=", "prepare;dur=", "total;dur="] {
        assert!(timing.contains(metric));
    }
    assert_eq!(visible.json["data"]["source"], "mux-visible");
    assert_eq!(visible.json["data"]["captureCols"], 80);
    assert_eq!(visible.json["data"]["captureRows"], 8);
    assert!(
        !visible.json["data"]["terminalBuffer"]
            .as_str()
            .unwrap()
            .contains("old row")
    );
    let full = running
        .call("GET", &format!("{path}?full=1"), "", &auth)
        .await;
    assert_eq!(full.status, 200, "{}", full.json);
    assert_eq!(full.json["data"]["source"], "mux-full-history");
    assert!(
        full.json["data"]["terminalBuffer"]
            .as_str()
            .unwrap()
            .contains("old row\r\nrow1")
    );
    let limited = running
        .call("GET", &format!("{path}?full=true&lines=1"), "", &auth)
        .await;
    assert_eq!(limited.status, 200, "{}", limited.json);
    assert_eq!(limited.json["data"]["historyLinesCut"], true);
    assert_eq!(limited.json["data"]["truncationReason"], "tail");
    assert!(
        !limited.json["data"]["terminalBuffer"]
            .as_str()
            .unwrap()
            .contains("old row")
    );
    running.stop().await;
}

async fn read_ready_terminal(running: &Running, path: &str, auth: &[(&str, &str)]) -> super::Reply {
    loop {
        let result = running.call("GET", path, "", auth).await;
        assert_eq!(result.status, 200, "{}", result.json);
        if result.json["data"]["terminalBuffer"]
            .as_str()
            .unwrap()
            .contains("ready")
        {
            return result;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn standalone_refuses_unconfirmed_panes_and_other_principals() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    let pid = tmux.pid();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    data.write(
        "mux-sessions.json",
        json!([
            {"sessionId":"wrong-process", "muxName":"reverie-ac", "pid":pid + 1},
            {"sessionId":"wrong-name", "muxName":"reverie-a", "pid":pid},
            {"sessionId":"guessed", "muxName":"reverie-ab", "pid":pid,"discovered":true},
            {"sessionId":"duplicate", "muxName":"reverie-aa", "pid":pid},
            {"sessionId":"duplicate", "muxName":"reverie-ad", "pid":pid}
        ]),
    );
    let running = terminal_office(&data).await;
    let guest = running.login("invited", PASSWORD).await.cookie();
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let auth = [("cookie", cookie.as_str())];
    let path = "/api/sessions/wrong-process/terminal";
    assert_eq!(running.call("GET", path, "", &[]).await.status, 401);
    assert_eq!(
        running
            .call("GET", path, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    for (id, status) in [
        ("wrong-process", 409),
        ("wrong-name", 409),
        ("guessed", 404),
        ("duplicate", 404),
        ("missing", 404),
    ] {
        let reply = running
            .call("GET", &format!("/api/sessions/{id}/terminal"), "", &auth)
            .await;
        assert_eq!(reply.status, status, "{id}: {}", reply.json);
        assert!(reply.json["data"].is_null());
    }
    running.stop().await;
}

async fn terminal_office(data: &Fixture) -> Running {
    let path = std::env::var_os("PATH").unwrap_or_default();
    Running::with_env(
        &data.0,
        false,
        &[
            ("PATH", &path),
            ("TMUX_TMPDIR", data.0.as_os_str()),
            ("REVERIE_TMUX_SOCKET", OsStr::new("mux-stats")),
        ],
    )
    .await
}

impl Drop for PrivateTmux {
    fn drop(&mut self) {
        let _ = self.client().arg("kill-server").output();
    }
}

#[tokio::test]
async fn standalone_inventory_only_measures_a_pid_confirmed_in_its_tmux_session() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    let pid = tmux.pid();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        "mux-sessions.json",
        json!([
            {"sessionId":"live","muxName":"reverie-ac","pid":pid},
            {"sessionId":"stale","muxName":"reverie-ab","pid":pid,"stats":{"cpuPercent":1}}
        ]),
    );
    let path = std::env::var_os("PATH").unwrap_or_default();
    let running = Running::with_env(
        &data.0,
        false,
        &[
            ("PATH", &path),
            ("TMUX_TMPDIR", data.0.as_os_str()),
            ("REVERIE_TMUX_SOCKET", OsStr::new("mux-stats")),
        ],
    )
    .await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let response = running
        .call("GET", INVENTORY, "", &[("cookie", &owner)])
        .await;
    assert_eq!(response.status, 200);
    let stats = &response.json["sessions"][0]["stats"];
    assert!(
        stats["memoryMB"].is_number() && stats["cpuPercent"].is_number(),
        "{}",
        response.json
    );
    assert!(stats["childCount"].is_u64() && stats["updatedAt"].is_u64());
    assert!(response.json["sessions"][1].get("stats").is_none());
    running.stop().await;
}
