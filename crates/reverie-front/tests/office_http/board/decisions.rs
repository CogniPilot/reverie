use super::{Fixture, PASSWORD, Running, account, fs, json, seed};
use crate::Reply;
use reverie_contracts::board_decisions::keys;
use serde_json::Value;

const DECISIONS: &str = "/api/board/decisions";
const ID: &str = "d:release";
const PATH: &str = "/api/board/decisions/d%3Arelease";
const CHOOSE: &str = "/api/board/decisions/d%3Arelease/choose";
const CLEAR: &str = "/api/board/decisions/d%3Arelease/clear";

async fn request(
    running: &Running,
    headers: &[(&str, &str)],
    method: &str,
    path: &str,
    body: Value,
) -> Reply {
    running.call(method, path, &body.to_string(), headers).await
}

fn added() -> Value {
    json!({"id":ID,"text":"Release today?","options":["Approve","Hold"],"recommendation":{"option":"approve","reason":"Checks passed"},"ifRev":7})
}

#[tokio::test]
async fn native_board_decisions_audit_one_choice_and_refuse_the_stale_prompt() {
    let data = Fixture::new();
    seed(&data);
    data.write("company.json", json!({"settings":[{"ownerName":"Casey"}]}));
    data.write("settings.json", json!({"structuredDecisionWrites":true}));
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let headers = [
        ("cookie", owner.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    let response = request(&running, &headers, "POST", DECISIONS, added()).await;
    assert_eq!(response.status, 200, "{}", response.json);
    let old = &response.json["data"]["item"];
    assert_eq!(old["id"], ID);
    assert_eq!(
        old["recommendation"],
        json!({"option":"Approve","reason":"Checks passed","by":"Casey"})
    );
    let old_key = read_key(&running, &owner, old, 8).await;

    let changed = request(
        &running,
        &headers,
        "PATCH",
        PATH,
        json!({"summary":"There is a release blocker","ifRev":8}),
    )
    .await;
    assert_eq!(changed.status, 200, "{}", changed.json);
    let current_key = read_key(&running, &owner, &changed.json["data"]["item"], 9).await;
    assert_ne!(old_key, current_key);

    let stale = request(
        &running,
        &headers,
        "POST",
        CHOOSE,
        json!({"option":"Approve","ifDecision":old_key}),
    )
    .await;
    assert_eq!(stale.status, 409);
    assert_eq!(
        stale.json["error"],
        "This decision changed. Review the updated card before choosing."
    );
    let missing_origin = request(
        &running,
        &[headers[0], headers[2]],
        "POST",
        CHOOSE,
        json!({"option":"Hold","ifDecision":current_key}),
    )
    .await;
    assert_eq!(missing_origin.status, 403);
    let chosen = request(
        &running,
        &headers,
        "POST",
        CHOOSE,
        json!({"option":"Hold","ifDecision":current_key}),
    )
    .await;
    assert_eq!(chosen.status, 200, "{}", chosen.json);
    assert_eq!(chosen.json["data"]["rev"], 10);
    assert_eq!(chosen.json["data"]["item"]["chosen"], "Hold");
    assert_eq!(chosen.json["data"]["item"]["clearedBy"], "owner");
    let closed = running.call("GET", PATH, "", &headers[..1]).await;
    assert_eq!(closed.json["data"], chosen.json["data"]);
    let repeat = request(
        &running,
        &headers,
        "POST",
        CHOOSE,
        json!({"option":"Approve","ifDecision":current_key}),
    )
    .await;
    assert_eq!(repeat.status, 409);
    let saved: Value =
        serde_json::from_slice(&fs::read(data.0.join("board.json")).unwrap()).unwrap();
    assert_eq!(saved["decisions"], json!([chosen.json["data"]["item"]]));
    assert_eq!(saved["issues"].as_array().unwrap().len(), 3);
    let audit = fs::read_to_string(data.0.join("chatrooms.json.audit.jsonl")).unwrap();
    let rows: Vec<Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2]["action"], "board-decision-choose");
    assert_eq!(rows[2]["option"], "Hold");
    running.stop().await;
}

async fn read_key(running: &Running, owner: &str, item: &Value, rev: u64) -> Value {
    let exact = running.call("GET", PATH, "", &[("cookie", owner)]).await;
    assert_eq!(exact.status, 200, "{}", exact.json);
    assert_eq!(exact.json["data"]["rev"], rev);
    assert_eq!(exact.json["data"]["item"], *item);
    let encoded = keys(&json!([item]).to_string()).unwrap();
    let key = serde_json::from_str::<Value>(&encoded).unwrap()[ID].clone();
    assert_eq!(exact.json["data"]["decisionKey"], key);
    key
}

#[tokio::test]
async fn disabled_structured_decisions_allow_existing_notes_and_dismissals() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        "board.json",
        json!({
            "version":1,"rev":0,"issues":[],"milestones":[],"wins":[],"blockers":[],
            "decisions":[{"id":ID,"text":"Review","options":["Yes","No"],"at":1}],
            "agents":{},"marks":[],"plans":{}
        }),
    );
    let running = Running::start(&data.0).await;
    data.write("settings.json", json!({"structuredDecisionWrites":true}));
    let owner = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let headers = [
        ("cookie", owner.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    for (method, path, body) in [
        ("POST", DECISIONS, added()),
        ("PATCH", PATH, json!({"options":["Go","Wait"]})),
        ("POST", CHOOSE, json!({"option":"Yes"})),
    ] {
        let response = request(&running, &headers, method, path, body).await;
        assert_eq!(response.status, 503, "{}", response.json);
    }
    let note = request(
        &running,
        &headers,
        "PATCH",
        PATH,
        json!({"summary":"Later"}),
    )
    .await;
    assert_eq!(note.status, 200, "{}", note.json);
    let dismissed = request(&running, &headers, "POST", CLEAR, json!({"ifRev":1})).await;
    assert_eq!(dismissed.status, 200, "{}", dismissed.json);
    assert_eq!(dismissed.json["data"]["item"]["summary"], "Later");
    assert_eq!(dismissed.json["data"]["item"]["clearedBy"], "owner");
    assert_eq!(dismissed.json["data"]["item"]["chosen"], Value::Null);
    running.stop().await;
}
