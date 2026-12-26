use super::{GENERAL_POST, PASSWORD, Running, mutate, read, seed_with_history};
use serde_json::json;

fn report_path(id: &str) -> String {
    format!("{GENERAL_POST}/{id}/report")
}

#[tokio::test]
async fn the_owner_reports_an_agents_message_to_the_coordinator_privately() {
    let fixture = seed_with_history(false);
    let db = rusqlite::Connection::open(fixture.0.join("chat.db")).unwrap();
    db.execute(
        "UPDATE rooms SET data = ?1 WHERE id = 'general'",
        [
            json!({"id":"general","name":"General","createdAt":100,"topic":"Welcome","members":[
            {"sessionId":"private","lastName":"Agent Name"},
            {"sessionId":"lead","lastName":"Lead","role":"coordinator"}]})
            .to_string(),
        ],
    )
    .unwrap();
    let by_lead = json!({"id":"lead-note","roomId":"general","at":20,"text":"Lead here",
        "from":{"kind":"agent","name":"Lead","sessionId":"lead"}});
    db.execute(
        "INSERT INTO messages VALUES ('general', 'lead-note', 20, ?1)",
        [by_lead.to_string()],
    )
    .unwrap();
    drop(db);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    for (path, cookie, body, status) in [
        (report_path("first"), &guest, json!({}), 403),
        (report_path("absent"), &owner, json!({}), 404),
        (report_path("deleted"), &owner, json!({}), 409),
        (report_path("lead-note"), &owner, json!({}), 400),
        (report_path("first"), &owner, json!({"why":"x"}), 400),
        (
            report_path("first"),
            &owner,
            json!({"reason":"x".repeat(1001)}),
            400,
        ),
    ] {
        let reply = mutate(&office, "POST", &path, cookie, body).await;
        assert_eq!(reply.status, status, "{path}: {}", reply.json);
    }
    let reported = mutate(
        &office,
        "POST",
        &report_path("first"),
        &owner,
        json!({"reason":"  off topic\n"}),
    )
    .await;
    assert_eq!(reported.status, 200, "{}", reported.json);
    let dm = reported.json["data"]["dmId"].as_str().unwrap().to_owned();
    let text = reported.json["data"]["message"]["text"].as_str().unwrap();
    assert!(
        text.starts_with("REPORT from the user about a message in ")
            && text.contains("(Jan 1, 1970, 12:00:00 AM UTC): ")
            && text.contains("Visible message")
            && text.contains(" Reason: ")
            && text.ends_with(" Please look into it and tell the user what you find."),
        "{text}"
    );
    let room = read(&office, &format!("/api/office/rooms/{dm}"), &owner).await;
    assert_eq!(room.status, 200, "{}", room.json);
    assert_eq!(room.json["data"]["messages"][0]["text"], text);
    let again = mutate(&office, "POST", &report_path("first"), &owner, json!({})).await;
    assert_eq!(again.status, 200, "{}", again.json);
    assert_eq!(again.json["data"]["dmId"], dm.as_str());
    let audit = std::fs::read_to_string(fixture.0.join("chatrooms.json.audit.jsonl")).unwrap();
    let records = audit
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|record| record["action"] == "report")
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["roomId"], "general");
    assert_eq!(records[0]["reason"], "  off topic\n");
    assert_eq!(records[0]["message"]["id"], "first");
    office.stop().await;
}
