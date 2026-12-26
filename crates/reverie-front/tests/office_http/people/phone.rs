use super::{PASSWORD, Running, mutate, read, seed_with_history};
use serde_json::json;

const SESSION: &str = "22222222-2222-4222-8222-222222222222";
const EMPLOYEE: &str = "11111111-1111-4111-8111-111111111111";

#[tokio::test]
async fn the_owner_reads_and_sets_phone_status_for_themselves_and_an_employee() {
    let fixture = seed_with_history(false);
    std::fs::write(
        fixture.0.join("company.json"),
        json!({"employees":[{"id":EMPLOYEE,"name":"Rex","sessionId":SESSION,"sessionGeneration":1}]}).to_string(),
    )
    .unwrap();
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let status = read(&office, "/api/chatrooms/phone-status", &owner).await;
    assert_eq!(status.status, 200, "{}", status.json);
    assert_eq!(
        status.json["data"],
        json!({"canSetOwn":true,"canSetAgents":true,"self":"owner","alertMode":{"source":"default","mode":"ring"}})
    );
    let refused = read(&office, "/api/chatrooms/phone-status", &guest).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    let own = mutate(
        &office,
        "PUT",
        "/api/chatrooms/phone-status/owner",
        &owner,
        json!({"mode":"silent"}),
    )
    .await;
    assert_eq!(own.status, 200, "{}", own.json);
    assert_eq!(own.json["data"]["alertMode"]["source"], "lease");
    assert_eq!(own.json["data"]["alertMode"]["mode"], "silent");
    assert_eq!(own.json["data"]["alertMode"]["then"], "ring");
    let bad = mutate(
        &office,
        "PUT",
        "/api/chatrooms/phone-status/owner",
        &owner,
        json!({"mode":"loud"}),
    )
    .await;
    assert_eq!(bad.status, 400, "{}", bad.json);
    let stranger = mutate(
        &office,
        "PUT",
        "/api/chatrooms/phone-status/33333333-3333-4333-8333-333333333333",
        &owner,
        json!({"mode":"ring"}),
    )
    .await;
    assert_eq!(stranger.status, 403, "{}", stranger.json);
    let rex = mutate(
        &office,
        "PUT",
        &format!("/api/chatrooms/phone-status/{SESSION}"),
        &owner,
        json!({"mode":"ring"}),
    )
    .await;
    assert_eq!(rex.status, 200, "{}", rex.json);
    assert_eq!(
        rex.json["data"]["alertMode"],
        json!({"source":"preference","mode":"ring"})
    );
    let audit = std::fs::read_to_string(fixture.0.join("chatrooms.json.audit.jsonl")).unwrap();
    let actions = audit
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .map(|line| (line["action"].clone(), line["target"].clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        actions,
        [
            (json!("phone-status-request"), json!("owner")),
            (json!("phone-status-changed"), json!("owner")),
            (json!("phone-status-request"), json!(SESSION)),
            (json!("phone-status-changed"), json!(SESSION)),
        ]
    );
    office.stop().await;
}
