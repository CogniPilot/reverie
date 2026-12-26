use super::{Fixture, INVITED, PASSWORD, PrivateTmux, Running, account, terminal_office};
use serde_json::{Value, json};
use std::time::Duration;

const LIST: &str = "/api/sessions";
const SESSION: &str = "fixture-tab";

async fn list(office: &Running, cookie: &str) -> crate::Reply {
    office.call("GET", LIST, "", &[("cookie", cookie)]).await
}

fn people(fixture: &Fixture) {
    fixture.write("owner-auth.json", account("owner", 1));
    fixture.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    fixture.roster(false);
}

fn register(fixture: &Fixture, pid: i32) {
    fixture.write(
        "mux-sessions.json",
        json!([
            {"sessionId":SESSION,"muxName":"reverie-ac","pid":pid,"createdAt":7,
             "workingDir":"/work/fixture","mode":"codex","name":"terminal name"},
            {"sessionId":"closed-tab","muxName":"reverie-ab","pid":pid,"mode":"shell"},
        ]),
    );
}

#[tokio::test]
async fn an_office_without_terminals_lists_no_sessions_for_its_owner_alone() {
    let fixture = Fixture::new();
    people(&fixture);
    fixture.write(
        "state.json",
        json!({"sessions":{"saved-only":{"id":"saved-only","name":"Kept","pinned":true}}}),
    );
    let office = Running::start(&fixture.0).await;
    let anonymous = office.call("GET", LIST, "", &[]).await;
    assert_eq!(anonymous.status, 401);
    assert_eq!(
        anonymous.json,
        json!({"success":false,"error":"Sign in first"})
    );
    let guest = office.login("invited", PASSWORD).await.cookie();
    let refused = list(&office, &guest).await;
    assert_eq!(refused.status, 403);
    assert_eq!(
        refused.json,
        json!({"success":false,"error":"This login has limited channel access"})
    );
    let owner = office.login("owner", PASSWORD).await.cookie();
    let agent = office
        .call(
            "GET",
            LIST,
            "",
            &[("cookie", &owner), ("x-reverie-parent-session", SESSION)],
        )
        .await;
    assert_eq!(agent.status, 403, "{}", agent.json);
    // A session the Office saved without a terminal is not an open session.
    let listed = list(&office, &owner).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    assert_eq!(listed.json, json!({"success":true,"data":[]}));
    assert_eq!(listed.headers["cache-control"], "no-store");
    let other = office.call("PATCH", LIST, "", &[("cookie", &owner)]).await;
    assert_eq!(other.status, 404);
    office.stop().await;
}

#[tokio::test]
async fn the_owner_lists_each_saved_session_whose_pane_tmux_reports() {
    let fixture = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&fixture.0) else {
        return;
    };
    people(&fixture);
    register(&fixture, tmux.pid());
    fixture.write(
        "state.json",
        json!({"sessions":{SESSION:{
            "id":SESSION,"pid":4,"status":"busy","name":"Ada","lastActivityAt":9,
            "customModel":{"endpointId":"local","modelId":"m1"},
            "__customModel":{"endpointId":"local","modelId":"m1","envKeys":["PRIVATE_KEY"]},
            "__envOverrides":{"CODEX_HOME":"/private/login"},
            "codexConfig":{"resumeSessionId":"thread-1"},"inputTokens":3,"outputTokens":4,
            "cliVersion":"9.9.9","ralphEnabled":true,
        }}}),
    );
    let office = terminal_office(&fixture).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let listed = list(&office, &owner).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    let rows = listed.json["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{}", listed.json);
    let row = &rows[0];
    for (key, expected) in [
        ("id", json!(SESSION)),
        ("pid", json!(tmux.pid())),
        ("status", json!("idle")),
        ("workingDir", json!("/work/fixture")),
        ("createdAt", json!(7)),
        ("lastActivityAt", json!(9)),
        ("name", json!("Ada")),
        ("mode", json!("codex")),
        ("customModel", json!({"endpointId":"local","modelId":"m1"})),
        ("codexConfig", json!({"resumeSessionId":"thread-1"})),
        ("claudeSessionId", json!("thread-1")),
        ("tokens", json!({"input":3,"output":4,"total":7})),
        ("runtimeHealth", json!("unknown")),
        ("runtimeHealthScope", json!("provider")),
        ("viewerHealth", json!("connected")),
        ("providerDispatchHeld", json!(false)),
        ("providerDispatchHoldKind", Value::Null),
        ("providerInputHeld", json!(false)),
    ] {
        assert_eq!(row[key], expected, "{key}: {row}");
    }
    let text = listed.json.to_string();
    for private in [
        "PRIVATE_KEY",
        "/private/login",
        "9.9.9",
        "ralph",
        "paneExit",
    ] {
        assert!(!text.contains(private), "{private}: {text}");
    }

    // The pane is found by its tmux session, so a replaced process is still the open session.
    tmux.execute(&["respawn-pane", "-k", "-t", "reverie-ac", "cat"]);
    let replaced = list(&office, &owner).await;
    assert_eq!(replaced.json["data"][0]["pid"], json!(tmux.pid()));

    // A session tmux no longer reports is closed, whatever the saved documents still say.
    tmux.execute(&["new-session", "-d", "-s", "unregistered", "cat"]);
    tmux.execute(&["kill-session", "-t", "reverie-ac"]);
    let closed = list(&office, &owner).await;
    assert_eq!(closed.json, json!({"success":true,"data":[]}));

    // A server that stopped behind its socket gives no report, and no report is no answer.
    tmux.execute(&["kill-session", "-t", "unregistered"]);
    let unknown = list(&office, &owner).await;
    assert_eq!(unknown.status, 503, "{}", unknown.json);
    assert_eq!(
        unknown.json,
        json!({"success":false,"error":"Office sessions are unavailable"})
    );
    office.stop().await;
}

#[tokio::test]
async fn a_local_pane_whose_agent_exited_stays_listed_with_its_exit() {
    let fixture = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&fixture.0) else {
        return;
    };
    people(&fixture);
    tmux.execute(&["set-option", "-t", "reverie-ac", "remain-on-exit", "on"]);
    register(&fixture, tmux.pid());
    let office = terminal_office(&fixture).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    assert!(list(&office, &owner).await.json["data"][0]["paneExit"].is_null());
    tmux.execute(&["respawn-pane", "-k", "-t", "reverie-ac", "exit 3"]);
    let exited = tokio::time::timeout(Duration::from_secs(5), exit_report(&office, &owner))
        .await
        .expect("the exited pane should be reported");
    let row = &exited["data"][0];
    assert_eq!(row["paneExit"]["status"], 3, "{row}");
    assert_eq!(row["runtimeHealth"], "dead");
    assert_eq!(row["viewerHealth"], "unknown");
    let first = row["paneExit"]["at"].as_f64().unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let again = list(&office, &owner).await;
    assert_eq!(
        again.json["data"][0]["paneExit"]["at"].as_f64(),
        Some(first)
    );
    office.stop().await;
}

async fn exit_report(office: &Running, owner: &str) -> Value {
    loop {
        let listed = list(office, owner).await;
        assert_eq!(listed.status, 200, "{}", listed.json);
        if !listed.json["data"][0]["paneExit"].is_null() {
            return listed.json;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
